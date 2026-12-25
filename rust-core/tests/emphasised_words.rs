#![allow(clippy::pedantic)]
//! A misspelling inside inline emphasis still gets reported.
//!
//! Excluding the emphasis delimiters, so `_réception_` stops reaching
//! `LanguageTool` as one token and coming back a French misspelling, moved the
//! word next to a skip with no character between -- which the exclusion
//! adjacency rule reads as "blanking split a word into a fragment" and drops.
//! The result was worse than the bug it fixed: every emphasised word in a
//! Markdown or Typst document was silently unchecked.
//!
//! Extraction tests could not see it. The text handed to the engines was right
//! in both cases; the diagnostic was thrown away afterwards. So this drives the
//! shipped binary and asserts on what the user is shown.

use std::path::Path;
use std::process::Command;

/// Harper alone: no server, no network, and it flags the typo on its own.
///
/// Built with `tempfile` rather than from a pid and a timestamp. The
/// hand-rolled version named the directory after `SystemTime::now()`, and
/// tests in one binary run in parallel threads: where the clock is coarser
/// than a nanosecond -- macOS among them -- two of them landed on the same
/// name and read each other's `.languagecheck.yaml`.
///
/// The returned handle must stay alive for as long as the directory is
/// needed; dropping it deletes the tree.
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("lang_check_emphasis")
        .tempdir()
        .expect("a temp workspace");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines:\n  harper:\n    enabled: true\n  languagetool:\n    enabled: false\n  spell_language: en-US\nrules:\n  typography.capitalization:\n    severity: \"off\"\n",
    )
    .unwrap();
    dir
}

/// The words the CLI reported a spelling diagnostic on.
fn misspellings(dir: &Path, name: &str, contents: &str, lang: &str) -> Vec<String> {
    std::fs::write(dir.join(name), contents).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(dir)
        .args(["check", name, "--lang", lang, "--format", "json"])
        .output()
        .expect("run language-check");
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    let parsed: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("JSON from {name}: {e}\n--- stdout ---\n{stdout}"));

    parsed
        .as_array()
        .expect("an array of diagnostics")
        .iter()
        .filter(|d| {
            d.get("unified_id").and_then(serde_json::Value::as_str) == Some("spelling.typo")
        })
        .map(|d| {
            // The CLI reports a position, so recover the word from the source.
            let line = d.get("line").and_then(serde_json::Value::as_u64).unwrap() as usize;
            let column = d.get("column").and_then(serde_json::Value::as_u64).unwrap() as usize;
            contents
                .lines()
                .nth(line - 1)
                .unwrap_or_default()
                .chars()
                .skip(column - 1)
                .take_while(|c| c.is_alphanumeric())
                .collect::<String>()
        })
        .collect()
}

#[test]
fn a_misspelling_inside_markdown_emphasis_is_reported() {
    let dir = workspace();
    assert_eq!(
        misspellings(
            dir.path(),
            "emph.md",
            "A _deliberatly_ wrong word.\n",
            "markdown"
        ),
        vec!["deliberatly"]
    );
}

#[test]
fn a_misspelling_inside_markdown_strong_emphasis_is_reported() {
    let dir = workspace();
    assert_eq!(
        misspellings(
            dir.path(),
            "strong.md",
            "A **deliberatly** wrong word.\n",
            "markdown"
        ),
        vec!["deliberatly"]
    );
}

#[test]
fn a_misspelling_inside_typst_emphasis_is_reported() {
    let dir = workspace();
    assert_eq!(
        misspellings(
            dir.path(),
            "emph.typ",
            "A _deliberatly_ wrong word.\n",
            "typst"
        ),
        vec!["deliberatly"]
    );
}

#[test]
fn a_misspelling_that_fills_latex_braces_is_reported_and_a_fragment_is_not() {
    let dir = workspace();
    assert_eq!(
        misspellings(
            dir.path(),
            "emph.tex",
            concat!(
                "\\documentclass{article}\n\\begin{document}\n",
                "We \\emph{seperate} the {recieve} parts, \\textbf{wich} is a \\emph{deliberatly wrong wierd} word.\n\n",
                "The G\\\"{o}del and \\emph{un}believable results by {B}ayes, see \\index{BUFFON} here.\n",
                "\\end{document}\n"
            ),
            "latex"
        ),
        vec!["seperate", "recieve", "wich", "deliberatly", "wierd"]
    );
}

#[test]
fn a_correctly_spelled_emphasised_word_is_not_reported() {
    let dir = workspace();
    // The delimiters must not reach the speller: `_reception_` sent whole is
    // what started this, reported with `_ reception` among its suggestions.
    assert!(
        misspellings(
            dir.path(),
            "clean.md",
            "A _reception_ was held.\n",
            "markdown"
        )
        .is_empty(),
        "an emphasised word that is spelled correctly must not be reported"
    );
}

#[test]
fn code_and_urls_inside_a_sentence_are_not_spell_checked() {
    let dir = workspace();
    let source = "Call `recieve` from <https://exmaple.org/teh> now.\n";
    assert!(
        misspellings(dir.path(), "code.md", source, "markdown").is_empty(),
        "inline code and link targets are not prose"
    );
}

#[test]
fn a_links_text_is_still_spell_checked() {
    let dir = workspace();
    assert_eq!(
        misspellings(
            dir.path(),
            "link.md",
            "See [the deliberatly wrong guide](https://example.org/x).\n",
            "markdown"
        ),
        vec!["deliberatly"]
    );
}

#[test]
fn emphasis_before_punctuation_does_not_invent_a_whitespace_complaint() {
    // Blanking a delimiter leaves a space where it was, so `_stressed_.`
    // reaches the engine as ` stressed .` -- which LanguageTool answers with
    // CONSECUTIVE_SPACES and COMMA_PARENTHESIS_WHITESPACE. Both land on the
    // blanked span itself, so the exclusion-overlap rule drops them; this is
    // the test that says so, because without it the emphasis fix would trade
    // one false positive for two.
    let dir = workspace();
    for (name, lang) in [("punct.md", "markdown"), ("punct.typ", "typst")] {
        let reported = misspellings(
            dir.path(),
            name,
            "A _stressed_. And *another*, then the end.\n",
            lang,
        );
        assert!(
            reported.is_empty(),
            "{lang} reported {reported:?} for emphasis before punctuation"
        );
    }
}

/// Each document alone, since what follows a word is what decides.
fn assert_misspellings(lang: &str, name: &str, cases: &[(&str, &[&str])]) {
    let dir = workspace();
    for (contents, expected) in cases {
        assert_eq!(
            misspellings(dir.path(), name, contents, lang),
            *expected,
            "{contents}"
        );
    }
}

#[test]
fn a_misspelling_touching_html_is_reported_and_a_fragment_is_not() {
    assert_misspellings(
        "html",
        "a.html",
        &[
            (
                "<li><strong>recieve</strong>: text here.</li>\n",
                &["recieve"],
            ),
            ("<p>We recieve<sup>1</sup> mail.</p>\n", &["recieve"]),
            (
                "<h1>Introducton<a href=\"#x\">¶</a></h1>\n",
                &["Introducton"],
            ),
            (
                "<p>We <a href=\"x\">seperate</a> mail.</p>\n",
                &["seperate"],
            ),
            ("<p>Ask the recieve<br>end.</p>\n", &["recieve"]),
            ("<p>We recieve&nbsp;mail.</p>\n", &["recieve"]),
            ("<p>He said &quot;recieve&quot; twice.</p>\n", &["recieve"]),
            ("<p>We sep<em>era</em>te mail.</p>\n", &[]),
            ("<p>See <b>[2]</b>'s mail.</p>\n", &[]),
            ("<p>Two caf&eacute;s don&rsquo;t open.</p>\n", &[]),
            ("<p>The 19<sup>th</sup> of H<sub>2</sub>O.</p>\n", &[]),
            ("<p>Many <code>foo()</code>s here.</p>\n", &[]),
        ],
    );
}

#[test]
fn a_misspelling_touching_other_markup_is_reported_and_a_fragment_is_not() {
    assert_misspellings(
        "markdown",
        "a.md",
        &[
            ("This is a recieve<br>it.\n", &["recieve"]),
            ("This is a recieve<!-- note --> it.\n", &["recieve"]),
        ],
    );
    assert_misspellings(
        "forester",
        "a.tree",
        &[
            ("\\p{This is a \\em{recieve} it.}\n", &["recieve"]),
            ("\\p{This is a recieve#{x} it.}\n", &["recieve"]),
            ("\\p{The #{k}th word, un\\em{recieve} it.}\n", &[]),
        ],
    );
    assert_misspellings(
        "typst",
        "a.typ",
        &[
            ("This is a recieve<lbl> it.\n", &["recieve"]),
            ("This is a recieve$x$ it.\n", &["recieve"]),
            ("This is a recieve~it.\n", &["recieve"]),
            ("The $k$th word.\n", &[]),
        ],
    );
    let latex = |body: &str| {
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n")
    };
    let cases = [
        ("This is a recieve\\label{x} it.", &["recieve"][..]),
        ("This is a recieve$^2$ it.", &["recieve"]),
        ("This is a recieve\\\\ it.", &["recieve"]),
        ("This is a recieve\\,it.", &["recieve"]),
        ("The $k$th and sub$n$ord word.", &[]),
        ("The tr\\`{e}s and ma\\~nana and a\\_strng word.", &[]),
    ]
    .map(|(body, expected)| (latex(body), expected));
    let cases: Vec<_> = cases.iter().map(|(text, e)| (text.as_str(), *e)).collect();
    assert_misspellings("latex", "a.tex", &cases);
}

#[test]
fn the_label_of_a_footnote_reference_is_not_reported() {
    assert_misspellings(
        "org",
        "a.org",
        &[
            ("A word[fn:1] and[fn:name] here.\n", &[]),
            ("A word[fn:: an inline recieve] here.\n", &["recieve"]),
        ],
    );
    assert_misspellings(
        "rst",
        "a.rst",
        &[
            ("A word [#f1]_ and [CIT2002]_ here.\n", &[]),
            (
                "A recieve [#f1]_ here.\n\n.. [#f1] The recieve note.\n",
                &["recieve", "recieve"],
            ),
        ],
    );
}

#[test]
fn code_and_link_targets_in_org_are_not_reported() {
    assert_misspellings(
        "org",
        "a.org",
        &[
            ("The =mial= option and ~recieve~ here.\n", &[]),
            (
                "See [[file:mial.org]] and [[https://x.org/mial][the seperate page]].\n",
                &["seperate"],
            ),
            ("A recieve =code= here, where a = b.\n", &["recieve"]),
        ],
    );
}

#[test]
fn a_note_on_its_directives_line_is_checked() {
    assert_misspellings(
        "rst",
        "a.rst",
        &[
            (".. note:: This is a recieve test.\n", &["recieve"]),
            (".. note:: This calls ``mial`` twice.\n", &[]),
            (".. image:: mial/recieve.png\n", &[]),
        ],
    );
}

#[test]
fn a_sentence_that_opens_with_code_has_its_capital_elsewhere() {
    let dir = workspace();
    // The other tests here have the rule off.
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines:\n  languagetool:\n    enabled: false\n",
    )
    .unwrap();
    for (name, contents, marks) in [
        ("a.md", "- `kaem` now supports it.\n", 0),
        ("a.rst", "* ``kaem`` now supports it.\n", 0),
        ("a.org", "=kaem= now supports it.\n", 0),
        ("a.md", "now it supports that.\n", 1),
    ] {
        std::fs::write(dir.path().join(name), contents).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
            .current_dir(dir.path())
            .args(["check", name])
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(
            report.matches("typography.capitalization").count(),
            marks,
            "{contents}{report}"
        );
    }
}
