//! The patterns of `include` and `exclude`, and the files they stand for.
//!
//! They are read as tsconfig, `.gitignore` and VS Code read theirs: relative
//! to the workspace, `*` and `?` within one folder or file name, and `**` for
//! any number of folders. What people write for the same place is the same
//! pattern: `docs`, `docs/`, `./docs` and `docs/**`.

use std::path::Path;

use regex::RegexSet;

use crate::config::{Config, default_exclude};
use crate::selection::RejectedBy;

/// Which list a pattern is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Include,
    Exclude,
}

/// How many patterns one with braces may stand for, and how deep they may nest.
const MOST_ALTERNATIVES: usize = 1000;
const DEEPEST_BRACES: usize = 8;

/// Patterns to compare paths with, each as the choices it offers.
///
/// Regular expressions, because a config can come with somebody else's project:
/// they are matched in linear time, where trying out what each `*` stands for
/// takes ages on `*a*a*a*a*a*b`.
#[derive(Debug, Default)]
pub struct Patterns(Vec<RegexSet>);

impl Patterns {
    /// Whether one of them matches `path`, relative to the workspace and with `/`.
    #[must_use]
    pub fn is_match(&self, path: &str) -> bool {
        self.0.iter().any(|pattern| pattern.is_match(path))
    }
}

/// Which files a config checks, with its patterns read once.
///
/// Reading them costs more than matching a path, so a walk makes one of these
/// and asks it about every file.
#[derive(Debug)]
pub struct PathFilter<'a> {
    config: &'a Config,
    root: &'a Path,
    include: Patterns,
    exclude: Patterns,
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
        self.config.include.is_empty() || self.include.is_match(&relative(path, self.root))
    }

    /// Whether `exclude` covers `path`.
    #[must_use]
    pub fn excludes(&self, path: &Path) -> bool {
        self.exclude.is_match(&relative(path, self.root))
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

/// The excludes a config has of its own, each on its own.
///
/// A reader can set those aside for one check. The built-in ones always hold.
#[derive(Debug)]
pub struct OwnExcludes<'a> {
    root: &'a Path,
    built_in: Patterns,
    own: Vec<(&'a str, Patterns)>,
}

impl<'a> OwnExcludes<'a> {
    #[must_use]
    pub fn new(config: &'a Config, root: &'a Path) -> Self {
        let built_in = default_exclude();
        let own = (config.exclude.iter())
            .filter(|pattern| !built_in.contains(pattern))
            .filter_map(|pattern| Some((pattern.as_str(), single_pattern(pattern, List::Exclude)?)))
            .collect();
        Self {
            root,
            built_in: pattern_set(&built_in, List::Exclude),
            own,
        }
    }

    /// The first pattern of the config that covers `path`, or `None` when a
    /// built-in one covers it as well.
    #[must_use]
    pub fn covering(&self, path: &Path) -> Option<&'a str> {
        let path = relative(path, self.root);
        if self.built_in.is_match(&path) {
            return None;
        }
        (self.own.iter())
            .find(|(_, files)| files.is_match(&path))
            .map(|(pattern, _)| *pattern)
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
pub fn single_pattern(pattern: &str, list: List) -> Option<Patterns> {
    Some(Patterns(vec![read(pattern, list).ok()?]))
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
fn pattern_set(patterns: &[String], list: List) -> Patterns {
    let read = patterns.iter().filter_map(|p| read(p, list).ok());
    Patterns(read.collect())
}

/// The files `pattern` stands for, or why it stands for none.
fn read(pattern: &str, list: List) -> Result<RegexSet, String> {
    if pattern.trim().is_empty() {
        return Err("An empty pattern matches no file; remove it.".to_string());
    }
    let unreadable = |why: &str| format!("\"{pattern}\" cannot be read: {why}.");
    let slashed: Vec<char> = pattern.replace('\\', "/").chars().collect();
    let mut globs = Vec::new();
    for alternative in alternatives(&slashed, &mut 0, 0).map_err(unreadable)? {
        // The nothing of `{a,}` is no path.
        if alternative.is_empty() {
            continue;
        }
        globs.extend(read_one(pattern, &alternative, list)?);
    }
    if globs.is_empty() {
        return Err(unreadable("it is empty"));
    }
    RegexSet::new(globs.iter().map(|glob| regex_of(glob))).map_err(|_| unreadable("it is too long"))
}

/// A glob without braces, whose `**` are all whole folders, as a regular expression.
fn regex_of(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    let mut regex = String::from("(?s)^");
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        at += 1;
        match c {
            '*' if chars.get(at) == Some(&'*') => {
                // With the `/` behind it, if it is not the last.
                at += 2;
                regex.push_str(if at > chars.len() { ".*" } else { "(?:.*/)?" });
            }
            '*' => regex.push_str("[^/]*"),
            '?' => regex.push_str("[^/]"),
            '[' => {
                let from = at;
                match class(&chars, &mut at) {
                    Some(_) => regex.push_str(&class_regex(&chars[from..at - 1])),
                    // Not reached: classes were read once already.
                    None => regex.push_str(r"\["),
                }
            }
            _ => regex.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    regex.push('$');
    regex
}

/// What is between the brackets of a class, which never stands for a `/`.
fn class_regex(characters: &[char]) -> String {
    let (negated, characters) = match characters {
        ['!', rest @ ..] => (true, rest),
        _ => (false, characters),
    };
    let member = |c: char| regex::escape(c.encode_utf8(&mut [0; 4]));
    let mut members = String::new();
    let mut rest = characters;
    while let [from, more @ ..] = rest {
        rest = more;
        if let ['-', to, after @ ..] = more {
            rest = after;
            // From a later character to an earlier one, there is none between them.
            if from <= to {
                members.extend([member(*from), "-".to_string(), member(*to)]);
            }
        } else {
            members.push_str(&member(*from));
        }
    }
    match (members.is_empty(), negated) {
        (true, true) => "[^/]".to_string(),
        (true, false) => r"[^\s\S]".to_string(),
        (false, true) => format!("[^/{members}]"),
        (false, false) => format!("[{members}&&[^/]]"),
    }
}

/// `pattern` from `at` on, once for each choice its braces offer.
///
/// Up to the closing brace when `depth` says that one is open. Classes keep
/// what is in them, and are written with `!` where they are negated with `^`.
fn alternatives(
    pattern: &[char],
    at: &mut usize,
    depth: usize,
) -> Result<Vec<String>, &'static str> {
    if depth > DEEPEST_BRACES {
        return Err("its braces are nested too deep");
    }
    let mut done = Vec::new();
    let mut open = vec![String::new()];
    while let Some(&c) = pattern.get(*at) {
        *at += 1;
        let endings = match c {
            '}' if depth > 0 => {
                done.append(&mut open);
                return Ok(done);
            }
            '}' => return Err("it has a } without a {"),
            ',' if depth > 0 => {
                done.append(&mut open);
                open.push(String::new());
                continue;
            }
            '{' => alternatives(pattern, at, depth + 1)?,
            '[' => vec![class(pattern, at).ok_or("it has a [ without a ]")?],
            _ => vec![c.to_string()],
        };
        if done.len() + open.len() * endings.len() > MOST_ALTERNATIVES {
            return Err("its braces offer too many choices");
        }
        open = (open.iter())
            .flat_map(|start| endings.iter().map(move |end| format!("{start}{end}")))
            .collect();
    }
    if depth > 0 {
        return Err("it has a { without a }");
    }
    Ok(open)
}

/// The class whose `[` is before `at`, which is left behind its `]`.
fn class(pattern: &[char], at: &mut usize) -> Option<String> {
    let negated = matches!(pattern.get(*at), Some('!' | '^'));
    let start = *at + usize::from(negated);
    // A `]` in the first place is one of the characters.
    let length = pattern.get(start + 1..)?.iter().position(|&c| c == ']')? + 1;
    *at = start + length + 1;
    let characters: String = pattern[start..start + length].iter().collect();
    Some(format!("[{}{characters}]", if negated { "!" } else { "" }))
}

/// The globs for `path`, one of the choices `pattern` offers.
fn read_one(pattern: &str, path: &str, list: List) -> Result<Vec<String>, String> {
    if path.starts_with('/') {
        return Err(format!(
            "\"{pattern}\" matches no file: patterns start at the workspace folder, without a / \
             in front."
        ));
    }
    let mut segments: Vec<String> = Vec::new();
    for segment in path.split('/').filter(|s| !matches!(*s, "" | ".")) {
        if segment == ".." {
            return Err(format!(
                "\"{pattern}\" matches no file: a pattern cannot leave the workspace folder with \
                 \"..\"."
            ));
        }
        match segment.strip_prefix("**") {
            // `**.md` means every `.md` file, at any depth.
            Some(rest) if !rest.is_empty() && !rest.starts_with('*') => {
                segments.extend(["**".to_string(), format!("*{rest}")]);
            }
            _ => segments.push(segment.to_string()),
        }
        segments.dedup_by(|next, last| next == "**" && last == "**");
        if segments
            .last()
            .is_some_and(|s| s != "**" && s.contains("**"))
        {
            return Err(format!(
                "\"{pattern}\" cannot be read: ** stands for whole folders, as in docs/**/*.md."
            ));
        }
    }
    // A name stands for the file and for the folder of that name. A name with a
    // wildcard selects files alone, so that `docs/*` is not all of `docs`;
    // excluding a folder that way does exclude what is in it.
    let names_folder = segments
        .last()
        .is_none_or(|last| last != "**" && (list == List::Exclude || !has_wildcard(last)));
    let path = segments.join("/");
    let folder = names_folder.then(|| {
        segments.push("**".to_string());
        segments.join("/")
    });
    Ok(std::iter::once(path)
        .filter(|path| !path.is_empty())
        .chain(folder)
        .collect())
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
    fn a_wildcard_stands_for_a_character_of_any_script() {
        for pattern in [
            "Gr?ße/*",
            "Gr[öo]ße/*",
            "Gr[!a]ße/*",
            "Gr[^a]ße/*",
            "Größe/?.md",
        ] {
            assert!(matches(pattern, List::Include, "Größe/日.md"), "{pattern}");
        }
        assert!(!matches("Größe/??.md", List::Include, "Größe/日.md"));
    }

    #[test]
    fn many_stars_are_no_work_on_a_long_name() {
        let pattern = format!("{}b", "*a".repeat(40));
        assert!(!matches(&pattern, List::Include, &"a".repeat(250)));
        let folders = format!("{}b", "**/a/".repeat(40));
        assert!(!matches(&folders, List::Include, &"a/".repeat(250)));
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
            ("*.{md,typ", "a { without a }"),
            ("*.md}", "a } without a {"),
            ("{,}", "it is empty"),
            (&"{a,b}".repeat(40), "too many choices"),
            (&"{".repeat(100_000), "nested too deep"),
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
