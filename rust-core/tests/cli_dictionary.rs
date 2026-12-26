#![allow(clippy::pedantic)]
//! `language-check dictionary`, and the flagged text in `check --format json` (issue 128).

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn workspace(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("lang_check_cli_dictionary")
        .tempdir()
        .expect("a temp workspace");
    for (name, content) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    dir
}

fn run(dir: &tempfile::TempDir, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .current_dir(dir.path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the CLI runs");
    // Ignored: a run that never reads its input may have closed it already.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn dictionary(dir: &tempfile::TempDir) -> String {
    std::fs::read_to_string(dir.path().join(".languagecheck/dictionary.txt")).unwrap_or_default()
}

const DOC: &str = "The Größenblorp is new.\n\nThe Größenblorp and the quuxterm.\n";

#[test]
fn json_gives_the_flagged_text_and_where_it_ends() {
    let dir = workspace(&[("doc.md", DOC)]);
    let found: Vec<serde_json::Value> =
        serde_json::from_str(&stdout(&run(&dir, &["check", "doc.md", "-f", "json"], ""))).unwrap();
    let spans: Vec<_> = found
        .iter()
        .map(|d| {
            let at = |key: &str| d[key].as_u64().unwrap();
            (
                d["text"].as_str().unwrap(),
                (at("line"), at("column")),
                (at("end_line"), at("end_column")),
            )
        })
        .collect();
    // Columns count characters: `Größenblorp` is 11 of them and 13 bytes.
    assert_eq!(
        spans,
        [
            ("Größenblorp", (1, 5), (1, 16)),
            ("Größenblorp", (3, 5), (3, 16)),
            ("quuxterm", (3, 25), (3, 33)),
        ]
    );
}

#[test]
fn unknown_words_can_be_listed_and_piped_back_into_add() {
    let dir = workspace(&[("a.md", DOC), ("sub/b.md", "One quuxterm, one zzyblat.\n")]);
    let bare = stdout(&run(&dir, &["dictionary", "unknown", ".", "--bare"], ""));
    assert_eq!(bare, "Größenblorp\nquuxterm\nzzyblat\n");

    let kept = bare.replace("zzyblat", "# zzyblat is a typo\n");
    stdout(&run(&dir, &["dictionary", "add", "-"], &kept));
    assert_eq!(dictionary(&dir), "Größenblorp\nquuxterm\n");

    let left = stdout(&run(&dir, &["dictionary", "unknown", ".", "--bare"], ""));
    assert_eq!(left, "zzyblat\n");
}

#[test]
fn unknown_as_json_has_counts_and_files() {
    let dir = workspace(&[("a.md", DOC), ("b.md", "One quuxterm, one zzyblat.\n")]);
    let args = [
        "dictionary",
        "unknown",
        ".",
        "--min-count",
        "2",
        "-f",
        "json",
    ];
    let words: serde_json::Value = serde_json::from_str(&stdout(&run(&dir, &args, ""))).unwrap();
    let summary: Vec<_> = words
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["word"].as_str().unwrap(),
                w["count"].as_u64().unwrap(),
                w["files"].as_array().unwrap().len(),
            )
        })
        .collect();
    assert_eq!(summary, [("Größenblorp", 2, 1), ("quuxterm", 2, 2)]);
}

#[test]
fn a_refused_word_is_named_and_the_others_are_added() {
    let dir = workspace(&[]);
    let output = run(
        &dir,
        &[
            "dictionary",
            "add",
            "blorp",
            "two words",
            "#tag",
            "quuxterm",
        ],
        "",
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("two words") && stderr.contains("#tag"),
        "{stderr}"
    );
    assert_eq!(dictionary(&dir), "blorp\nquuxterm\n");
}

#[test]
fn a_word_accepted_already_is_not_added_again() {
    let dir = workspace(&[(".languagecheck/dictionary.txt", "blorp\n")]);
    let said = stdout(&run(&dir, &["dictionary", "add", "Blorp"], ""));
    assert!(said.contains("accepted already"), "{said}");
    assert_eq!(dictionary(&dir), "blorp\n");
}

#[test]
fn words_go_where_the_config_says() {
    let config = "dictionaries:\n  add_to: words/project.txt\n";
    let dir = workspace(&[(".languagecheck.yaml", config)]);
    stdout(&run(&dir, &["dictionary", "add", "blorp"], ""));
    let list = std::fs::read_to_string(dir.path().join("words/project.txt")).unwrap();
    assert_eq!(list, "blorp\n");
    assert_eq!(dictionary(&dir), "");
}

#[test]
fn adding_to_a_sites_dictionary_is_refused() {
    let dir = workspace(&[(".languagecheck.yaml", "dictionaries:\n  add_to: site\n")]);
    let output = run(&dir, &["dictionary", "add", "blorp"], "");
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(dictionary(&dir), "");
}

#[test]
fn a_call_that_could_do_nothing_is_an_error() {
    let dir = workspace(&[("a.md", DOC)]);
    for (args, stdin) in [
        (&["dictionary", "add"][..], ""),
        (&["dictionary", "add", "-"], "\n# only a comment\n"),
        (&["dictionary", "add", "-", "blorp"], "quuxterm\n"),
        (&["dictionary", "unknown", ".", "--min-count", "0"], ""),
        (&["dictionary", "unknown", "missing.md"], ""),
        (&["dictionary", "unknown", ".", "--bare", "-f", "json"], ""),
    ] {
        let output = run(&dir, args, stdin);
        assert!(!output.status.success(), "{args:?}: {output:?}");
    }
    assert_eq!(dictionary(&dir), "");
}

#[test]
fn no_files_to_check_is_said() {
    let dir = workspace(&[("notes.unknownext", "blorp")]);
    let output = run(&dir, &["dictionary", "unknown", "."], "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stderr.contains("no files to check"),
        "{output:?}"
    );
}

#[test]
fn a_language_file_says_which_forms_of_a_word_are_right() {
    let doc = "We blorpferred it, and they were blorpfering the Quuxterm.\n\n\
               Two Quuxterms and a zorbterm are here, and more zorbterms.\n";
    let dir = workspace(&[
        ("doc.md", doc),
        (".languagecheck/dictionary.txt", "zorbterm\n"),
        (
            ".languagecheck/dictionary.en.txt",
            "# Names\nQuuxterm\nblorpfer/refer\n*zorbterms\ntwo words\n",
        ),
    ]);
    let output = run(&dir, &["check", "doc.md", "-f", "json"], "");
    let found: Vec<serde_json::Value> = serde_json::from_str(&stdout(&output)).unwrap();
    let flagged: Vec<_> = found.iter().map(|d| d["text"].as_str().unwrap()).collect();
    assert_eq!(flagged, ["blorpfering", "Quuxterms", "zorbterms"]);
    let told = String::from_utf8_lossy(&output.stderr);
    assert!(
        told.contains("dictionary.en.txt:5: not a single word"),
        "{told}"
    );
}

/// The first suggestion of each finding of `check`, by flagged text.
fn suggestions(dir: &tempfile::TempDir) -> Vec<(String, Vec<String>)> {
    let found: Vec<serde_json::Value> =
        serde_json::from_str(&stdout(&run(dir, &["check", "doc.md", "-f", "json"], ""))).unwrap();
    found
        .iter()
        .map(|d| {
            let offered = d["suggestions"].as_array().unwrap();
            (
                d["text"].as_str().unwrap().to_string(),
                offered
                    .iter()
                    .map(|s| s.as_str().unwrap().to_string())
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn a_typo_of_a_dictionary_word_suggests_that_word_first() {
    let dir = workspace(&[
        (
            ".languagecheck.yaml",
            "dictionaries:\n  paths: [words.txt]\n",
        ),
        (".languagecheck/dictionary.txt", "Kubernetix\n"),
        ("words.txt", "blorpword\n"),
        (
            "doc.md",
            "We run Kuberentix here.\n\nThe Kubernetx and the blorpwrod are new.\n",
        ),
    ]);
    let found = suggestions(&dir);
    let first: Vec<_> = found
        .iter()
        .map(|(text, offered)| (text.as_str(), offered.first().map(String::as_str)))
        .collect();
    assert_eq!(
        first,
        [
            ("Kuberentix", Some("Kubernetix")),
            ("Kubernetx", Some("Kubernetix")),
            ("blorpwrod", Some("blorpword")),
        ]
    );
    // The engine's own stay, after it.
    assert!(
        found[0].1.iter().skip(1).any(|s| s == "Kubernetes"),
        "{found:?}"
    );
    // A dictionary word that is not close is not offered.
    assert!(!found[0].1.contains(&"blorpword".to_string()), "{found:?}");
}

/// Some Windows editors begin a file with a byte order mark.
#[test]
fn a_byte_order_mark_is_no_part_of_the_first_word() {
    for name in [
        ".languagecheck/dictionary.txt",
        ".languagecheck/dictionary.en.txt",
        "words.txt",
    ] {
        let dir = workspace(&[
            (
                ".languagecheck.yaml",
                "dictionaries: { paths: [words.txt] }\n",
            ),
            ("a.md", "I see a Zorbblat here.\n"),
            ("words.txt", ""),
            (name, "\u{feff}Zorbblat\n"),
        ]);
        let left = stdout(&run(&dir, &["dictionary", "unknown", ".", "--bare"], ""));
        assert_eq!(left, "", "{name}");
    }

    let dir = workspace(&[]);
    stdout(&run(
        &dir,
        &["dictionary", "add", "-"],
        "\u{feff}Zorbblat\n",
    ));
    assert_eq!(dictionary(&dir), "Zorbblat\n");
}

#[test]
fn an_entry_that_could_never_match_is_refused_with_the_reason() {
    let dir = workspace(&[]);
    let words = [
        "dictionary",
        "add",
        "*nope",
        "...",
        "123",
        "foo,",
        "C++",
        "word/model",
    ];
    let output = run(&dir, &words, "");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    for said in [
        "\"*nope\" begins",
        "\"...\" has no",
        "\"123\" has no",
        "\"foo,\" ends",
    ] {
        assert!(stderr.contains(said), "{said}: {stderr}");
    }
    assert!(stderr.contains("warning: \"word/model\""), "{stderr}");
    assert!(!stderr.contains("C++"), "{stderr}");
    assert_eq!(dictionary(&dir), "C++\nword/model\n");
}

/// Harper reports the parts of a compound, and has no word for either.
#[test]
fn a_slip_in_a_listed_compound_is_offered_the_listed_part() {
    let dir = workspace(&[
        (".languagecheck/dictionary.txt", "Zorblat-Fizz\n"),
        ("doc.md", "We saw Zorblat-Fiz and Zorbalt-Fizz here.\n"),
    ]);
    let found = suggestions(&dir);
    for (part, right) in [("Fiz", "Fizz"), ("Zorbalt", "Zorblat")] {
        let offered = &found.iter().find(|(text, _)| text == part).expect(part).1;
        assert_eq!(offered[0], right, "{found:?}");
    }
    let listed = found.iter().filter(|(text, _)| text == "Zorblat");
    assert!(listed.into_iter().all(|(_, offered)| offered.is_empty()));
}

/// As some programs on macOS write it: the letter, and then its accent.
#[test]
fn a_word_with_its_accents_apart_is_one_word() {
    let text = "We saw Kro\u{308}zlig and a nai\u{308}ve recieve here.\n";
    let dir = workspace(&[("doc.md", text)]);
    let unknown = ["dictionary", "unknown", ".", "--bare"];
    assert_eq!(stdout(&run(&dir, &unknown, "")), "Krözlig\nrecieve\n");
    stdout(&run(&dir, &["dictionary", "add", "Krözlig"], ""));
    let found = suggestions(&dir);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "recieve");
}
