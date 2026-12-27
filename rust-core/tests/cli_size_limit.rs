#![allow(clippy::pedantic)]
//! `performance.max_file_size` is about the file, however it is cut up for checking.

use std::path::Path;
use std::process::Command;

fn check(workspace: &Path, config: &str) -> Vec<String> {
    let engines = "engines: {harper: true, spell_language: en-US}\n";
    std::fs::write(
        workspace.join(".languagecheck.yaml"),
        format!("{engines}{config}"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace)
        .args(["check", "doc.md", "--format", "json"])
        .output()
        .expect("the CLI runs");
    assert!(output.status.success(), "{output:?}");
    let found: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    found
        .iter()
        .map(|d| d["unified_id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_file_over_the_limit_is_not_checked_and_says_so() {
    let workspace = tempfile::tempdir().unwrap();
    // Ten passages, each far below the limit that the file is over.
    let text = "One sentnce here.\n\n".repeat(10);
    std::fs::write(workspace.path().join("doc.md"), &text).unwrap();
    let limit = |bytes: usize| format!("performance: {{max_file_size: {bytes}}}\n");

    assert_eq!(
        check(workspace.path(), &limit(text.len())),
        ["spelling.typo"; 10]
    );
    let over = limit(text.len() - 1);
    assert_eq!(
        check(workspace.path(), &over),
        ["languagecheck.file-too-large"]
    );
    let silent = format!("{over}rules: {{languagecheck.file-too-large: {{severity: off}}}}\n");
    assert_eq!(check(workspace.path(), &silent), [] as [&str; 0]);
}
