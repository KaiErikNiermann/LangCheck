//! The patterns of `include` and `exclude`, and the files they stand for.
//!
//! They are read as tsconfig, `.gitignore` and VS Code read theirs: relative
//! to the workspace, `*` and `?` within one folder or file name, and `**` for
//! any number of folders. What people write for the same place is the same
//! pattern: `docs`, `docs/`, `./docs` and `docs/**`.

use std::path::Path;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::config::Config;
use crate::selection::RejectedBy;

/// Which list a pattern is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Include,
    Exclude,
}

/// Which files a config checks, with its patterns read once.
///
/// Reading them costs more than matching a path, so a walk makes one of these
/// and asks it about every file.
#[derive(Debug)]
pub struct PathFilter<'a> {
    config: &'a Config,
    root: &'a Path,
    include: GlobSet,
    exclude: GlobSet,
}

impl<'a> PathFilter<'a> {
    #[must_use]
    pub fn new(config: &'a Config, root: &'a Path) -> Self {
        Self {
            config,
            root,
            include: pattern_set(&config.include, List::Include),
            exclude: pattern_set(&config.exclude, List::Exclude),
        }
    }

    /// Whether `include` selects `path`, which it does when it is empty.
    ///
    /// Paths may be absolute or relative to the workspace.
    #[must_use]
    pub fn includes(&self, path: &Path) -> bool {
        self.config.include.is_empty() || self.include.is_match(relative(path, self.root))
    }

    /// Whether `exclude` covers `path`.
    #[must_use]
    pub fn excludes(&self, path: &Path) -> bool {
        self.exclude.is_match(relative(path, self.root))
    }

    /// The list that turns `path` away, or `None` for a file that is checked.
    ///
    /// `include` selects and `exclude` subtracts, so an excluded path stays
    /// excluded however explicitly `include` names it.
    #[must_use]
    pub fn rejected_by(&self, path: &Path) -> Option<RejectedBy> {
        if !self.config.admits_type(path) {
            Some(RejectedBy::FileTypes)
        } else if !self.includes(path) {
            Some(RejectedBy::Include)
        } else if self.excludes(path) {
            Some(RejectedBy::Exclude)
        } else {
            None
        }
    }

    /// Whether this project checks `path` at all. A config file is never checked.
    #[must_use]
    pub fn checks(&self, path: &Path) -> bool {
        !Config::is_config_file(path) && self.rejected_by(path).is_none()
    }

    /// Whether `exclude` covers everything in `folder`, so that a walk can pass it by.
    #[must_use]
    pub fn excludes_folder(&self, folder: &Path) -> bool {
        // A name no pattern is written for: only one for the whole folder matches it.
        self.excludes(&folder.join("\u{1}any\u{1}"))
    }
}

/// Why `pattern` stands for no file, if it cannot.
#[must_use]
pub fn pattern_problem(pattern: &str) -> Option<String> {
    read(pattern, List::Include).err()
}

/// One pattern on its own, for asking which files it stands for.
///
/// `None` when it cannot be read, which [`pattern_problem`] explains.
#[must_use]
pub fn single_pattern(pattern: &str, list: List) -> Option<GlobSet> {
    set_of(read(pattern, list).ok()?)
}

/// `path` as the patterns are written: from the workspace, with `/` on every platform.
#[must_use]
pub fn relative(path: &Path, root: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let text = relative.to_string_lossy().replace('\\', "/");
    text.strip_prefix("./").map(str::to_string).unwrap_or(text)
}

/// All of `patterns` as one set. One that cannot be read is left out: refusing
/// to check a file because a pattern has a typo is the worse of the two failures.
fn pattern_set(patterns: &[String], list: List) -> GlobSet {
    let globs = patterns.iter().filter_map(|p| read(p, list).ok()).flatten();
    set_of(globs.collect()).unwrap_or_default()
}

fn set_of(globs: Vec<globset::Glob>) -> Option<GlobSet> {
    let mut set = GlobSetBuilder::new();
    for glob in globs {
        set.add(glob);
    }
    set.build().ok()
}

/// The globs `pattern` stands for, or why it stands for none.
fn read(pattern: &str, list: List) -> Result<Vec<globset::Glob>, String> {
    let slashed = pattern.replace('\\', "/");
    if pattern.trim().is_empty() {
        return Err("An empty pattern matches no file; remove it.".to_string());
    }
    if slashed.starts_with('/') {
        return Err(format!(
            "\"{pattern}\" matches no file: patterns start at the workspace folder, without a / \
             in front."
        ));
    }
    let mut segments: Vec<String> = Vec::new();
    for segment in slashed.split('/').filter(|s| !matches!(*s, "" | ".")) {
        if segment == ".." {
            return Err(format!(
                "\"{pattern}\" matches no file: a pattern cannot leave the workspace folder with \
                 \"..\"."
            ));
        }
        match segment.strip_prefix("**") {
            None | Some("") => segments.push(segment.to_string()),
            // `**.md` means every `.md` file, at any depth.
            Some(rest) if !rest.starts_with('*') => {
                segments.extend(["**".to_string(), format!("*{rest}")]);
            }
            Some(_) => segments.push(segment.to_string()),
        }
        if segments
            .last()
            .is_some_and(|s| s != "**" && s.contains("**"))
        {
            return Err(format!(
                "\"{pattern}\" cannot be read: ** stands for whole folders, as in docs/**/*.md."
            ));
        }
    }
    let path = segments.join("/");
    // A name stands for the file and for the folder of that name. A name with a
    // wildcard selects files alone, so that `docs/*` is not all of `docs`;
    // excluding a folder that way does exclude what is in it.
    let names_folder = segments
        .last()
        .is_none_or(|last| last != "**" && (list == List::Exclude || !has_wildcard(last)));
    let mut globs = vec![path.clone()];
    if names_folder {
        globs.push(if path.is_empty() {
            "**".to_string()
        } else {
            format!("{path}/**")
        });
    }
    globs
        .iter()
        .filter(|glob| !glob.is_empty())
        .map(|glob| {
            GlobBuilder::new(glob)
                .literal_separator(true)
                .backslash_escape(false)
                .empty_alternates(true)
                .build()
                .map_err(|error| format!("\"{pattern}\" cannot be read: {}.", error.kind()))
        })
        .collect()
}

/// Whether `segment` has a `*` or `?` that is not written as itself, in brackets.
fn has_wildcard(segment: &str) -> bool {
    let mut in_class = false;
    segment.chars().any(|c| {
        match c {
            '[' => in_class = true,
            ']' => in_class = false,
            _ => {}
        }
        !in_class && matches!(c, '*' | '?')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, list: List, path: &str) -> bool {
        single_pattern(pattern, list).unwrap().is_match(path)
    }

    #[test]
    fn the_ways_to_write_a_folder_are_one_pattern() {
        for pattern in [
            "docs",
            "docs/",
            "./docs",
            "./docs/",
            "docs/**",
            ".//docs//",
            "docs\\",
            ".\\docs\\**",
        ] {
            for list in [List::Include, List::Exclude] {
                assert!(matches(pattern, list, "docs/a.md"), "{pattern}");
                assert!(matches(pattern, list, "docs/deep/er/a.md"), "{pattern}");
                assert!(!matches(pattern, list, "docs.md"), "{pattern}");
                assert!(!matches(pattern, list, "other/docs/a.md"), "{pattern}");
            }
        }
    }

    #[test]
    fn a_star_stays_in_its_folder_and_two_do_not() {
        assert!(matches("docs/*.md", List::Include, "docs/a.md"));
        assert!(!matches("docs/*.md", List::Include, "docs/deep/a.md"));
        assert!(!matches("docs/?.md", List::Include, "docs//.md"));
        for pattern in ["docs/**/*.md", "docs/**.md", "./docs/**.md"] {
            assert!(matches(pattern, List::Include, "docs/a.md"), "{pattern}");
            assert!(
                matches(pattern, List::Include, "docs/deep/a.md"),
                "{pattern}"
            );
            assert!(!matches(pattern, List::Include, "docs/a.typ"), "{pattern}");
            assert!(!matches(pattern, List::Include, "a.md"), "{pattern}");
        }
    }

    #[test]
    fn a_wildcard_takes_folders_only_when_excluding() {
        assert!(!matches("docs/*", List::Include, "docs/deep/a.md"));
        assert!(matches("docs/*", List::Exclude, "docs/deep/a.md"));
        assert!(!matches("docs/*.md", List::Exclude, "docs/deep/a.md"));
    }

    #[test]
    fn a_dot_is_the_whole_workspace() {
        for pattern in [".", "./", "**", "./**"] {
            assert!(matches(pattern, List::Include, "docs/a.md"), "{pattern}");
        }
    }

    #[test]
    fn braces_offer_a_choice_and_brackets_write_a_character_as_itself() {
        assert!(matches("docs/*.{md,typ}", List::Include, "docs/a.typ"));
        assert!(!matches("docs/*.{md,typ}", List::Include, "docs/a.tex"));
        assert!(matches(
            "a[*][{]b[}] [[]1[]].md",
            List::Include,
            "a*{b} [1].md"
        ));
        // Bracketed, a star is no wildcard, so the name can be a folder's.
        assert!(matches("a[*]", List::Include, "a*/b.md"));
    }

    #[test]
    fn a_pattern_that_can_match_nothing_says_why() {
        for (pattern, why) in [
            ("", "empty"),
            ("  ", "empty"),
            ("/docs/*.md", "without a / in front"),
            ("../notes", "cannot leave the workspace"),
            ("docs**", "** stands for whole folders"),
            ("a**b.md", "** stands for whole folders"),
            ("***", "** stands for whole folders"),
            ("docs/[ab.md", "cannot be read"),
            ("*.{md,typ", "cannot be read"),
        ] {
            let problem = pattern_problem(pattern).unwrap_or_default();
            assert!(problem.contains(why), "{pattern:?}: {problem:?}");
        }
        assert_eq!(pattern_problem("./Abschnitte/**.typ"), None);
    }

    #[test]
    fn a_folder_is_passed_by_only_when_all_of_it_is_excluded() {
        let config = Config {
            exclude: vec![
                "**/node_modules/**".into(),
                "docs/*.md".into(),
                "old".into(),
            ],
            ..Config::default()
        };
        let root = Path::new("/ws");
        let filter = PathFilter::new(&config, root);
        assert!(filter.excludes_folder(Path::new("/ws/a/node_modules")));
        assert!(filter.excludes_folder(Path::new("/ws/old")));
        assert!(!filter.excludes_folder(Path::new("/ws/docs")));
    }
}
