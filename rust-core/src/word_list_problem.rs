//! What a word list has that is of no use, and where.

use std::fmt;
use std::path::{Path, PathBuf};

/// Lines of a word list that do less than they say, or a list that is not read.
///
/// Says where and why, and never what is on the line: a list can be a link to anything,
/// and what that holds must not end up in a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordListProblem {
    /// The file, or `None` when there is none to point at, and `message` names it.
    pub file: Option<PathBuf>,
    /// The lines concerned, from 1. Empty when it is the file as a whole.
    pub lines: Vec<usize>,
    /// Without a capital or a full stop, to be put after the place.
    pub message: String,
    /// The language whose dictionary would solve it, when one can be downloaded.
    pub installable: Option<String>,
}

impl WordListProblem {
    /// `message` about the whole of `file`.
    pub fn of_file(file: impl Into<PathBuf>, message: impl Into<String>) -> Self {
        Self {
            file: Some(file.into()),
            lines: Vec::new(),
            message: message.into(),
            installable: None,
        }
    }

    /// `message` about some lines of `file`.
    pub fn of_lines(
        file: impl Into<PathBuf>,
        lines: Vec<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            lines,
            ..Self::of_file(file, message)
        }
    }

    /// `message` about a list that cannot be found.
    pub fn without_file(message: impl Into<String>) -> Self {
        Self {
            file: None,
            lines: Vec::new(),
            message: message.into(),
            installable: None,
        }
    }

    /// The file as a client is told it: from the workspace at `root` with `/` between
    /// folders, or whole when it is elsewhere.
    #[must_use]
    pub fn file_from(&self, root: &Path) -> Option<String> {
        let file = self.file.as_deref()?;
        let inside = file.strip_prefix(root).ok().map(Path::to_path_buf);
        let inside = inside.or_else(|| {
            let root = root.canonicalize().ok()?;
            Some(file.strip_prefix(root).ok()?.to_path_buf())
        });
        Some(inside.map_or_else(
            || file.to_string_lossy().into_owned(),
            |inside| {
                let folders: Vec<_> = inside.iter().map(|part| part.to_string_lossy()).collect();
                folders.join("/")
            },
        ))
    }
}

/// For a terminal or a log: the place first, as a compiler puts it.
impl fmt::Display for WordListProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{}:", file.display())?;
            if let Some(line) = self.lines.first() {
                write!(f, "{line}:")?;
            }
            write!(f, " ")?;
        }
        write!(f, "{}", self.message)?;
        if self.lines.len() > 1 {
            write!(f, " (lines like this in the file: {})", self.lines.len())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_reads_with_its_place_first() {
        let lines = |lines: &[usize]| WordListProblem::of_lines("w.txt", lines.to_vec(), "no word");
        assert_eq!(lines(&[3]).to_string(), "w.txt:3: no word");
        assert_eq!(
            lines(&[3, 7]).to_string(),
            "w.txt:3: no word (lines like this in the file: 2)"
        );
        assert_eq!(
            WordListProblem::of_file("w.txt", "not read").to_string(),
            "w.txt: not read"
        );
        assert_eq!(
            WordListProblem::without_file("no w.txt").to_string(),
            "no w.txt"
        );
    }

    #[test]
    fn a_file_is_told_from_the_workspace_when_it_is_in_there() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("terms").join("w.txt");
        let told = |file: PathBuf| WordListProblem::of_file(file, "").file_from(dir.path());
        assert_eq!(told(inside).as_deref(), Some("terms/w.txt"));
        let real = dir.path().canonicalize().unwrap().join("w.txt");
        assert_eq!(told(real).as_deref(), Some("w.txt"));
        let elsewhere = std::env::temp_dir().join("elsewhere.txt");
        assert_eq!(
            told(elsewhere.clone()),
            elsewhere.to_str().map(String::from)
        );
    }
}
