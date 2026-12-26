//! What an engine that reads markup as markup is sent for words beside it.

use lang_check::prose::{ExtractOptions, extract_with_fallback};

/// The text of each range of `document`, with what was skipped left out, as `LanguageTool`
/// reads it.
fn read(document: &str, language: &str) -> Vec<String> {
    extract_with_fallback(document, language, None, None, &ExtractOptions::default())
        .unwrap()
        .iter()
        .map(|range| {
            let passage = range.passage(document);
            let mut text = String::new();
            let mut at = 0;
            for (start, end) in passage.skipped {
                text.push_str(&passage.text[at..start]);
                at = end;
            }
            text.push_str(&passage.text[at..]);
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect()
}

#[test]
fn words_parted_by_markup_alone_stay_apart() {
    for (language, document, expected) in [
        (
            "markdown",
            "We sent the letter<br>today and left.",
            "letter today",
        ),
        (
            "html",
            "<p>We sent the letter<br>today and left.</p>",
            "letter today",
        ),
        (
            "html",
            "<p>We sent the letter&nbsp;today and left.</p>",
            "letter today",
        ),
        (
            "latex",
            r"We sent the letter\\today and left.",
            "letter today",
        ),
        (
            "latex",
            r"We sent it at noon\,today and left.",
            "noon today",
        ),
        (
            "typst",
            "We sent the #emph[letter] today and left.",
            "the letter today",
        ),
        (
            "typst",
            "We sent the letter~today and left.",
            "letter today",
        ),
        (
            "typst",
            "We sent the #term[letter][today and] left.",
            "letter today and left",
        ),
    ] {
        let all = read(document, language).join(" | ");
        assert!(all.contains(expected), "{language} {document:?}: {all:?}");
    }
}

#[test]
fn a_word_with_markup_inside_stays_one() {
    for (language, document, expected) in [
        ("markdown", "We went un*believ*ably far.", "unbelievably"),
        (
            "html",
            "<p>We went un<em>believ</em>ably far.</p>",
            "unbelievably",
        ),
        ("latex", r"We went un\emph{believ}ably far.", "unbelievably"),
        ("typst", "We went un#emph[believ]ably far.", "unbelievably"),
    ] {
        let all = read(document, language).join(" | ");
        assert!(all.contains(expected), "{language} {document:?}: {all:?}");
    }
}
