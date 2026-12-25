#![allow(clippy::pedantic)]
//! What `.languagecheck.yaml` says about reading a document reaches `language-check check`.

use std::process::Command;

/// The words Harper reported as misspelled in `text`, checked as `name`.
fn misspelled(config: &str, name: &str, text: &str) -> Vec<String> {
    let workspace = tempfile::tempdir().expect("a temp workspace");
    let base = "engines:\n  harper: true\n  spell_language: en-US\n";
    std::fs::write(
        workspace.path().join(".languagecheck.yaml"),
        format!("{base}{config}"),
    )
    .unwrap();
    std::fs::write(workspace.path().join(name), text).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(workspace.path())
        .args(["check", name, "--format", "json"])
        .output()
        .expect("the CLI runs");
    let found: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    ["recieve", "seperate"]
        .into_iter()
        .filter(|word| found.to_string().contains(word))
        .map(str::to_string)
        .collect()
}

#[test]
fn the_latex_skip_lists_are_applied() {
    let text = "We recieve mail.\n\n\\begin{prooftree}\nWe seperate it.\n\\end{prooftree}\n";
    assert_eq!(misspelled("", "doc.tex", text), ["recieve", "seperate"]);
    let skip = "languages:\n  latex:\n    skip_environments: [prooftree]\n";
    assert_eq!(misspelled(skip, "doc.tex", text), ["recieve"]);
}
