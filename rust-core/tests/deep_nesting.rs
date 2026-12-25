//! Markup nested far deeper than anyone writes must not overflow the stack.
//!
//! An overflow aborts the process, so the editor loses the server with every open
//! document. The server checks on threads with 2 MiB of stack, and so does this.

use lang_check::prose::{ProseExtractor, latex::LatexExtras};

/// The number of ranges in `text`, or the error.
fn extract(id: &'static str, text: String) -> Result<usize, String> {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let language = lang_check::languages::resolve_ts_language(id);
            ProseExtractor::new(language)
                .and_then(|mut e| e.extract(&text, id, &LatexExtras::default()))
                .map(|ranges| ranges.len())
                .map_err(|e| e.to_string())
        })
        .expect("the thread starts")
        .join()
        .expect("it does not panic")
}

fn nested(id: &str, depth: usize) -> Vec<String> {
    let around = |open: &str, close: &str| {
        let (open, close) = (open.repeat(depth), close.repeat(depth));
        format!("{open}word{close}")
    };
    let in_latex = |body: String| format!("\\begin{{document}}{body}\\end{{document}}");
    match id {
        "html" => vec![
            around("<div>", "</div>"),
            around("<b>", "</b>"),
            around("<b>", ""),
        ],
        "typst" => vec![around("#[", "]"), around("#box[", "]"), around("- ", "")],
        "latex" | "sweave" => vec![
            in_latex(around("{", "}")),
            in_latex(around("\\emph{", "}")),
            in_latex(around("\\footnote{", "}")),
        ],
        "forester" => vec![around("\\p{", "}"), around("\\em{", "}")],
        "bibtex" => vec![format!(
            "@article{{a, abstract = {{{}}}}}",
            around("{", "}")
        )],
        "markdown" => vec![around("[", "](u)"), around("*a ", "*"), around("> ", "")],
        "org" => vec![around("*", "*"), around("[[", "]]")],
        "rst" => vec![around("- ", ""), around("*", "*")],
        "tinylang" => vec![around("(", ")"), around("{", "}")],
        _ => unreachable!("{id} is not in the table"),
    }
}

const FORMATS: &[&str] = &[
    "html", "typst", "latex", "sweave", "forester", "bibtex", "markdown", "org", "rst", "tinylang",
];

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    for id in FORMATS {
        // Just under and far past the limit.
        for depth in [300, 5_000] {
            for text in nested(id, depth) {
                let start: String = text.chars().take(30).collect();
                if let Err(error) = extract(id, text) {
                    assert!(
                        error.contains("levels deep"),
                        "{id} {depth} {start}: {error}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_document_nested_too_deep_says_so() {
    let error = extract("html", nested("html", 5_000).remove(0)).expect_err("it is too deep");
    assert!(error.contains("1000 levels deep"), "{error}");
}

#[test]
fn ordinary_nesting_is_read() {
    assert_eq!(extract("html", nested("html", 100).remove(0)), Ok(1));
    assert_eq!(extract("typst", nested("typst", 100).remove(0)), Ok(1));
}
