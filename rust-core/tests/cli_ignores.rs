#![allow(clippy::pedantic)]
//! The findings ignored in an editor, in the CLI.

use std::process::{Command, Output};

use lang_check::hashing::{DiagnosticFingerprint, IgnoreStore};

const DOC: &str = "I recieve a letter.\n\nThe zorblat is new.\n";

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines: { harper: true, languagetool: false }\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("doc.md"), DOC).unwrap();
    dir
}

fn run(dir: &tempfile::TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(dir.path())
        .args(args)
        .output()
        .expect("the CLI runs")
}

/// The findings of `check`, each with the text it is about and its message.
fn found(output: &Output) -> Vec<(String, String)> {
    let found: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let part = |d: &serde_json::Value, key: &str| d[key].as_str().unwrap().to_string();
    found
        .iter()
        .map(|d| (part(d, "text"), part(d, "message")))
        .collect()
}

fn texts(output: &Output) -> Vec<String> {
    found(output).into_iter().map(|(text, _)| text).collect()
}

/// Ignores the finding about `word`, as the server does for an editor.
fn ignore(dir: &tempfile::TempDir, word: &str) {
    ignore_in(dir, DOC, word);
}

fn ignore_in(dir: &tempfile::TempDir, doc: &str, word: &str) {
    let all = found(&run(dir, &["check", "doc.md", "-f", "json"]));
    let (_, message) = all.iter().find(|(text, _)| text == word).unwrap();
    let start = doc.find(word).unwrap();
    let mut store = IgnoreStore::load(dir.path()).unwrap();
    store.ignore(&DiagnosticFingerprint::new(
        message,
        doc,
        start,
        start + word.len(),
    ));
}

#[test]
fn check_leaves_out_what_was_ignored_in_the_editor() {
    let dir = workspace();
    assert_eq!(
        texts(&run(&dir, &["check", "doc.md", "-f", "json"])),
        ["recieve", "zorblat"]
    );
    ignore(&dir, "recieve");
    assert_eq!(
        texts(&run(&dir, &["check", "doc.md", "-f", "json"])),
        ["zorblat"]
    );
}

#[test]
fn fix_leaves_an_ignored_finding_as_it_is() {
    let dir = workspace();
    ignore(&dir, "recieve");
    let output = run(&dir, &["fix", "doc.md"]);
    assert!(output.status.success(), "{output:?}");
    let after = std::fs::read_to_string(dir.path().join("doc.md")).unwrap();
    assert!(after.contains("I recieve a letter."), "{after}");
}

#[test]
fn an_unreadable_store_is_said_and_ignores_nothing() {
    let dir = workspace();
    std::fs::create_dir_all(dir.path().join(".languagecheck")).unwrap();
    std::fs::write(dir.path().join(".languagecheck/ignores.json"), "{").unwrap();
    let output = run(&dir, &["check", "doc.md", "-f", "json"]);
    assert_eq!(texts(&output), ["recieve", "zorblat"]);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        said.contains("Could not read the ignored findings"),
        "{said}"
    );
}

#[test]
fn a_fix_beside_an_ignored_finding_does_not_bring_it_back() {
    let dir = workspace();
    let text = "I recieve a seperate letter.\n";
    std::fs::write(dir.path().join("doc.md"), text).unwrap();
    ignore_in(&dir, text, "recieve");
    let output = run(&dir, &["fix", "doc.md"]);
    assert!(output.status.success(), "{output:?}");
    let after = std::fs::read_to_string(dir.path().join("doc.md")).unwrap();
    assert_eq!(after, "I recieve a separate letter.\n");
    let output = run(&dir, &["check", "doc.md", "-f", "json"]);
    assert_eq!(texts(&output), [] as [&str; 0]);
}

#[test]
fn fix_inserts_what_is_missing_and_keeps_the_word_before_it() {
    let dir = workspace();
    std::fs::write(dir.path().join("doc.md"), "However we went to the shop.\n").unwrap();
    let output = run(&dir, &["fix", "doc.md"]);
    assert!(output.status.success(), "{output:?}");
    let after = std::fs::read_to_string(dir.path().join("doc.md")).unwrap();
    assert_eq!(after, "However, we went to the shop.\n");
}
