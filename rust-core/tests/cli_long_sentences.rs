#![allow(clippy::pedantic)]
//! A long sentence is reported whatever markup it has in it (issue 129).

use std::process::Command;

/// A sentence of about 60 words, with `markup` in the middle of it.
fn long_sentence(markup: &str) -> String {
    let words = "and then the reader follows the same plain line of thought ";
    format!(
        "The reader starts here {}{markup} {}until the end.\n",
        words.repeat(2),
        words.repeat(3)
    )
}

/// How many long-sentence findings `text` gets as a file called `name`.
fn long_sentence_findings(name: &str, text: &str) -> usize {
    let dir = tempfile::Builder::new()
        .prefix("lang_check_cli_long_sentences")
        .tempdir()
        .unwrap();
    std::fs::write(dir.path().join(name), text).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(dir.path())
        .args(["check", name, "-f", "json"])
        .output()
        .expect("the CLI runs");
    let found: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stderr)));
    found
        .iter()
        .filter(|d| d["message"].as_str().unwrap().contains("words long"))
        .count()
}

fn assert_reported(file: &str, wrap: impl Fn(&str) -> String, markups: &[&str]) {
    let missed: Vec<&str> = markups
        .iter()
        .copied()
        .filter(|markup| long_sentence_findings(file, &wrap(&long_sentence(markup))) != 1)
        .collect();
    assert!(missed.is_empty(), "not reported once in {file}: {missed:?}");
}

#[test]
fn in_typst() {
    let markups = [
        "",
        "@key",
        "#cite(<key>)",
        "#highlight[marked]",
        "#strong[bold]",
        "$x + y$",
        "/* a comment */",
        "`code`",
        "#footnote[A short note.]",
        "@key Karl",
        "@key, and",
        "@key 12 people",
    ];
    assert_reported("a.typ", str::to_string, &markups);
}

#[test]
fn in_markdown() {
    let markups = [
        "",
        "[@key]",
        "`code`",
        "$x + y$",
        "[a link](https://example.com)",
    ];
    assert_reported("a.md", str::to_string, &markups);
}

#[test]
fn in_latex() {
    let markups = [
        "",
        r"\cite{key}",
        r"\texttt{code}",
        "$x + y$",
        r"\emph{word}",
    ];
    let document = |body: &str| {
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\\end{{document}}\n")
    };
    assert_reported("a.tex", document, &markups);
}
