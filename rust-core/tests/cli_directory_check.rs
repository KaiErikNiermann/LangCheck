#![allow(clippy::pedantic)]
//! The CLI's directory mode, driven as a subprocess.
//!
//! Regression coverage for a silent failure: a directory run that finds none of the
//! files it should prints "No issues found." and exits 0, which is indistinguishable
//! from a clean corpus.

use std::path::Path;
use std::process::Command;

/// A workspace directory that is unique, and removed when the handle drops.
///
/// Built with `tempfile` rather than from a pid and a timestamp. The
/// hand-rolled version named the directory after `SystemTime::now()`, and
/// tests in one binary run in parallel threads: where the clock is coarser
/// than a nanosecond -- macOS among them -- two of them landed on the same
/// name, shared one `.languagecheck.yaml`, and read each other's config. The
/// symptom was a severity override that worked locally and reported the
/// category default in CI. `tempfile` creates the directory with O_EXCL and
/// retries, so the name cannot collide.
///
/// The returned handle must stay alive for as long as the directory is
/// needed; dropping it deletes the tree.
fn temp_workspace(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .expect("a temp workspace")
}

fn write(dir: &Path, name: &str, contents: &str) {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
}

#[test]
fn checking_a_directory_visits_every_matching_file() {
    let workspace = temp_workspace("lang_check_cli_dir");
    // Two of markdown's extensions, one nested, plus a file of another language that
    // must not be picked up.
    write(workspace.path(), "top.md", "This sentance is wrong.\n");
    write(
        workspace.path(),
        "nested/deep.markdown",
        "Another mispeling here.\n",
    );
    write(
        workspace.path(),
        "ignored.tree",
        "\\p{A third mispeling.}\n",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace.path())
        .args(["check", ".", "--lang", "markdown", "--format", "json"])
        .output()
        .expect("the CLI runs");
    assert!(output.status.success(), "{output:?}");

    let diagnostics: Vec<serde_json::Value> =
        serde_json::from_slice(&output.stdout).expect("valid JSON array");
    let files: std::collections::HashSet<&str> = diagnostics
        .iter()
        .filter_map(|d| d["file"].as_str())
        .collect();

    assert!(
        files.iter().any(|f| f.ends_with("top.md")),
        "the .md file was not checked: {files:?}"
    );
    assert!(
        files.iter().any(|f| f.ends_with("deep.markdown")),
        "the nested .markdown file was not checked: {files:?}"
    );
    assert!(
        !files.iter().any(|f| f.ends_with("ignored.tree")),
        "a file of another language was checked: {files:?}"
    );
}

/// A directory holds more than one format, and `check <dir>` has to visit all
/// of them.
///
/// The file list was globbed from the extensions of a single language, and
/// that language was auto-detected from the *directory* path -- which is not a
/// file and has no extension, so it fell back to Markdown. Checking a project
/// therefore walked its `.md` files and silently skipped every `.html`,
/// `.tex`, `.typ` and `.org` in it, reporting a clean result for files it had
/// never opened.
///
/// Each file was also checked *as* that one language, so a `.html` reached on
/// some other path would have been parsed as Markdown.
#[test]
fn checking_a_directory_visits_every_format_not_just_one() {
    let workspace = temp_workspace("lang_check_cli_formats");
    write(workspace.path(), "notes.md", "A mispeling in Markdown.\n");
    write(
        workspace.path(),
        "page.html",
        "<h1>Title</h1>\n<p>A mispeling in HTML.</p>\n",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace.path())
        .args(["check", ".", "--format", "json"])
        .output()
        .expect("the CLI runs");
    assert!(output.status.success(), "{output:?}");

    let diagnostics: Vec<serde_json::Value> =
        serde_json::from_slice(&output.stdout).expect("valid JSON array");
    let files: std::collections::BTreeSet<String> = diagnostics
        .iter()
        .filter_map(|d| d["file"].as_str().map(str::to_string))
        .collect();

    assert!(
        files.iter().any(|f| f.ends_with("notes.md")),
        "the Markdown file was not checked: {files:?}"
    );
    assert!(
        files.iter().any(|f| f.ends_with("page.html")),
        "the HTML file was not checked: {files:?}"
    );
}

/// `--lang` still pins the language, for a directory of files the extension
/// does not identify.
#[test]
fn an_explicit_lang_still_applies_to_every_file_in_a_directory() {
    let workspace = temp_workspace("lang_check_cli_explicit");
    write(workspace.path(), "a.md", "A mispeling here.\n");
    write(workspace.path(), "b.md", "Another mispeling.\n");

    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace.path())
        .args(["check", ".", "--lang", "markdown", "--format", "json"])
        .output()
        .expect("the CLI runs");
    assert!(output.status.success(), "{output:?}");

    let diagnostics: Vec<serde_json::Value> =
        serde_json::from_slice(&output.stdout).expect("valid JSON array");
    assert!(diagnostics.len() >= 2, "{diagnostics:?}");
}

/// The config was read as Markdown when named, and its keys reported as typos.
#[test]
fn the_config_file_is_not_checked_when_named() {
    let workspace = temp_workspace("lang_check_cli_config");
    write(
        workspace.path(),
        ".languagecheck.yaml",
        "engines:\n  harper: true # a mispeling\n",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace.path())
        .args(["check", ".languagecheck.yaml"])
        .output()
        .expect("the CLI runs");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        ".languagecheck.yaml is a config file, never checked."
    );
}

/// A run that opens no file looks like a clean one unless it says so.
#[test]
fn a_config_that_selects_nothing_is_said_with_its_reason() {
    let workspace = temp_workspace("lang_check_cli_nothing");
    write(workspace.path(), "docs/a.md", "A mispeling.\n");
    let check = |config: &str| {
        write(workspace.path(), ".languagecheck.yaml", config);
        let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
            .current_dir(workspace.path())
            .args(["check", ".", "--format", "json"])
            .output()
            .expect("the CLI runs");
        let found: Vec<serde_json::Value> =
            serde_json::from_slice(&output.stdout).expect("valid JSON array");
        (found.len(), String::from_utf8(output.stderr).unwrap())
    };

    let (found, said) = check("include: [/docs]\n");
    assert_eq!(found, 0);
    assert!(said.contains("no files to check"), "{said}");
    assert!(
        said.contains("patterns start at the workspace folder"),
        "{said}"
    );

    let (found, said) = check("include: [./docs/**.md]\n");
    assert_eq!(found, 1);
    assert!(!said.contains("no files to check"), "{said}");
}

/// The files `check` reports a finding in, given that every file has one.
fn checked(workspace: &Path, target: &str) -> Vec<String> {
    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace)
        .args(["check", target, "--format", "json"])
        .output()
        .expect("the CLI runs");
    assert!(output.status.success(), "{output:?}");
    let found: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e} in the output of check {target}: {output:?}"));
    let mut files: Vec<String> = found
        .iter()
        .map(|d| d["file"].as_str().unwrap().replace('\\', "/"))
        .collect();
    files.sort();
    files.dedup();
    files
}

/// The patterns are written from the workspace folder, and a path with a `..` in it was
/// compared with them as it stood.
#[test]
fn a_path_is_the_same_file_however_it_is_written() {
    let workspace = temp_workspace("lang_check_cli_paths");
    let root = workspace.path().join("project");
    for file in ["docs/a.md", "docs/deep/b.md", "notes/c.md"] {
        write(&root, file, "We recieve it.\n");
    }
    write(
        &root,
        ".languagecheck.yaml",
        "include: [\"docs/*.md\", notes]\n",
    );

    let absolute = root.join("docs");
    for target in [
        "docs",
        "./docs",
        "docs/",
        "notes/../docs",
        "../project/docs",
        absolute.to_str().unwrap(),
    ] {
        let files = checked(&root, target);
        assert_eq!(files.len(), 1, "check {target}: {files:?}");
        assert!(files[0].ends_with("docs/a.md"), "check {target}: {files:?}");
    }
    assert_eq!(checked(&root, "../project/docs/a.md"), ["docs/a.md"]);
    assert_eq!(checked(&root, "."), ["docs/a.md", "notes/c.md"]);
}

/// A program reads what `--format json` prints, whatever the config says of the file.
#[test]
fn a_file_the_config_leaves_out_is_an_empty_list_in_json() {
    let workspace = temp_workspace("lang_check_cli_json");
    write(workspace.path(), "a.md", "We recieve it.\n");
    write(workspace.path(), ".languagecheck.yaml", "exclude: [a.md]\n");
    for target in ["a.md", ".languagecheck.yaml", "."] {
        assert_eq!(checked(workspace.path(), target), [] as [&str; 0]);
    }
}

/// The folder a run starts in is a place, not a pattern.
#[test]
fn a_folder_named_like_a_pattern_is_checked() {
    let workspace = temp_workspace("lang_check_cli_brackets");
    let root = workspace.path().join("[draft] {1}");
    write(&root, "[a]/README.MD", "We recieve it.\n");
    assert_eq!(checked(&root, "."), ["[a]/README.MD"]);
    assert_eq!(checked(&root, "[a]"), ["[a]/README.MD"]);
}

/// The walk followed the link for as long as the name could grow.
#[cfg(unix)]
#[test]
fn a_link_to_a_folder_above_does_not_go_on_for_ever() {
    let workspace = temp_workspace("lang_check_cli_loop");
    write(workspace.path(), "docs/a.md", "We recieve it.\n");
    for link in ["docs/up", "docs/again"] {
        std::os::unix::fs::symlink("..", workspace.path().join(link)).unwrap();
    }
    assert_eq!(checked(workspace.path(), "."), ["docs/a.md"]);
}
