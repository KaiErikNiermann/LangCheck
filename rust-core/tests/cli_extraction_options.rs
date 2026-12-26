#![allow(clippy::pedantic)]
//! What `.languagecheck.yaml` says about reading a document reaches `language-check check`.

use std::process::Command;

/// What `check` prints about `text`, checked as `name`: the findings and the warnings.
fn check(config: &str, name: &str, text: &str) -> (String, String) {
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
    assert!(output.status.success(), "{output:?}");
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// The planted words Harper reported as misspelled.
fn misspelled(config: &str, name: &str, text: &str) -> Vec<String> {
    let found = check(config, name, text).0;
    ["recieve", "seperate"]
        .into_iter()
        .filter(|word| found.contains(word))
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

#[test]
fn the_typst_function_lists_are_applied() {
    // One long sentence only when `term` is known to stand in the line.
    let text = "We walked to the old town and then we went to the market where we bought \
                bread and cheese and apples for lunch\n#term()\nEngland was the next place \
                that we wanted to see with our friends and their dogs and children in the \
                summer of that year.\n";
    let found = |config: &str| check(config, "doc.typ", text).0;
    assert!(!found("").contains("words long"), "{}", found(""));
    let listed = found("typst:\n  inline_functions: [term]\n");
    assert!(listed.contains("words long"), "{listed}");
}

#[test]
fn a_typst_name_that_cannot_be_meant_is_warned_about() {
    let (_, warnings) = check(
        "typst:\n  inline_functions: [\"#gls\"]\n",
        "doc.typ",
        "Text.\n",
    );
    assert!(warnings.contains("Write \"gls\"."), "{warnings}");
    let (_, warnings) = check("typst:\n  inline_functions: [gls]\n", "doc.typ", "Text.\n");
    assert!(!warnings.contains("typst."), "{warnings}");
}

#[test]
fn the_range_size_limit_is_applied() {
    // Split at 30 bytes, `a an` stands across a split and no range has both words.
    let text = "We went to the market and there we bought a an apple for the way home.\n";
    let count = |config: &str| {
        let found: Vec<serde_json::Value> =
            serde_json::from_str(&check(config, "doc.md", text).0).unwrap();
        found.len()
    };
    let whole = count("");
    let split = count("performance: { max_range_bytes: 30 }\n");
    assert_ne!(whole, split, "the limit changed nothing");
}
