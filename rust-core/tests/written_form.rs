#![allow(clippy::pedantic)]
#![cfg(unix)]
//! Findings fitted to the document's format, driven through the CLI.
//!
//! The engine is a provider that always answers the same, so what differs
//! between two runs is what the core made of the file's format.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

/// Holds `z.B.` and, straight after it, a quoted word.
const TEXT: &str = "Obst, z.B. \"Kiwi\" und mehr.\n";

fn workspace() -> tempfile::TempDir {
    let workspace = tempfile::tempdir().expect("a temp workspace");
    let at = |needle: &str| TEXT.find(needle).unwrap();
    let finding = |start: usize, len: usize, suggestion: &str| {
        json!({"start_byte": start, "end_byte": start + len, "message": "m",
               "suggestions": [suggestion], "rule_id": "r", "severity": 2, "confidence": 1.0})
    };
    let findings = json!([
        finding(at("z.B."), 4, "z.\u{a0}B."),
        finding(at("\"Kiwi"), 1, "\u{201e}"),
    ]);
    let provider = workspace.path().join("provider.sh");
    std::fs::write(
        &provider,
        format!("#!/bin/sh\ncat > /dev/null\nprintf '%s' '{findings}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        workspace.path().join(".languagecheck.yaml"),
        format!(
            "engines:\n  harper: false\n  languagetool: false\n  external:\n    - name: probe\n      command: \"{}\"\nlanguages:\n  extensions:\n    typst: [txt]\n",
            provider.display()
        ),
    )
    .unwrap();
    workspace
}

fn run(workspace: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace)
        .args(args)
        .output()
        .expect("the CLI runs");
    String::from_utf8(output.stdout).unwrap()
}

/// The suggestions of each finding `check` reports on `file`.
fn offered(workspace: &Path, file: &str) -> Vec<String> {
    offered_in(workspace, file, TEXT)
}

/// `TEXT` alone in a region read as `format`, between comments `open` and `close` delimit.
fn region(open: &str, close: &str, format: &str) -> String {
    format!(
        "{open} lang-check-begin type:{format}{close}\n\n{TEXT}\n{open} lang-check-end{close}\n"
    )
}

/// The same, of a file that holds `text`.
fn offered_in(workspace: &Path, file: &str, text: &str) -> Vec<String> {
    std::fs::write(workspace.join(file), text).unwrap();
    let report: Value =
        serde_json::from_str(&run(workspace, &["check", file, "--format", "json"])).unwrap();
    let mut found = Vec::new();
    suggestions_in(&report, &mut found);
    found
}

fn suggestions_in(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => match map.get("suggestions") {
            Some(Value::Array(all)) => {
                found.extend(all.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            _ => map.values().for_each(|v| suggestions_in(v, found)),
        },
        Value::Array(all) => all.iter().for_each(|v| suggestions_in(v, found)),
        _ => {}
    }
}

#[test]
fn check_fits_findings_to_the_format() {
    let workspace = workspace();
    let path = workspace.path();
    for typst in ["doc.typ", "doc.txt"] {
        assert_eq!(offered(path, typst), ["z.~B."], "{typst}");
    }
    assert_eq!(offered(path, "doc.tex"), ["z.~B.", "\u{201e}"]);
    assert_eq!(offered(path, "doc.md"), ["z.\u{a0}B.", "\u{201e}"]);
}

#[test]
fn check_fits_findings_to_the_format_of_a_region() {
    let workspace = workspace();
    let path = workspace.path();
    let in_markdown = |format| offered_in(path, "doc.md", &region("<!--", " -->", format));
    assert_eq!(in_markdown("latex"), ["z.~B.", "\u{201e}"]);
    assert_eq!(in_markdown("typst"), ["z.~B."]);
    for (file, comment) in [("doc.tex", "%"), ("doc.typ", "//")] {
        assert_eq!(
            offered_in(path, file, &region(comment, "", "markdown")),
            ["z.\u{a0}B.", "\u{201e}"],
            "{file}"
        );
    }
}

#[test]
fn fix_writes_a_tie_in_typst() {
    let workspace = workspace();
    let file = workspace.path().join("doc.typ");
    std::fs::write(&file, TEXT).unwrap();
    run(workspace.path(), &["fix", "doc.typ"]);
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        TEXT.replace("z.B.", "z.~B.")
    );
}
