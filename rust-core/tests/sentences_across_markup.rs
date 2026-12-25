#![allow(clippy::pedantic)]
//! One sentence stays one range whatever inline markup it has in it, in every format.
//!
//! A sentence that is cut is checked in halves: its length is missed, and each half looks
//! like a sentence that starts or ends wrong (issue 129). The text after the markup starts
//! with a capital, since text that goes on in lower case is joined by another rule.

use lang_check::prose::ProseExtractor;
use lang_check::prose::latex::LatexExtras;

struct Format {
    id: &'static str,
    /// The document around a paragraph, which goes where `%` is.
    document: &'static str,
    /// Stands in a sentence.
    inline: &'static [&'static str],
    /// Ends a sentence.
    block: &'static [&'static str],
}

const FORMATS: &[Format] = &[
    Format {
        id: "typst",
        document: "%\n",
        inline: &[
            "@key",
            "`c`",
            "$x$",
            "_Hans_",
            "/* c */",
            "#link(\"u\")[Hans]",
            "#footnote[N.]",
        ],
        block: &["\n\n", "$ x $", "#figure[]"],
    },
    Format {
        id: "latex",
        document: "\\begin{document}\n%\n\\end{document}\n",
        inline: &[
            "\\cite{k}",
            "\\texttt{c}",
            "$x$",
            "\\(x\\)",
            "\\emph{Hans}",
            "% c\n",
            "\\ref{k}",
            "\\url{https://e.com}",
            "\\footnote{N.}",
            "\\verb|c|",
        ],
        block: &[
            "\n\n",
            "\\par ",
            "\\section{}",
            "\\begin{verbatim}c\\end{verbatim}",
        ],
    },
    Format {
        id: "sweave",
        document: "\\begin{document}\n%\n\\end{document}\n",
        inline: &["\\cite{k}", "$x$", "% c\n", "\\footnote{N.}"],
        block: &["\n\n", "\\par "],
    },
    Format {
        id: "markdown",
        document: "%\n",
        inline: &[
            "`c`",
            "_Hans_",
            "[Hans](https://e.com)",
            "<https://e.com>",
            "<!-- c -->",
            "[^1]",
            "\n",
        ],
        block: &["\n\n", "\n\n```\nc\n```\n\n"],
    },
    Format {
        id: "html",
        document: "<p>%</p>\n",
        inline: &[
            "<code>c</code>",
            "<em>Hans</em>",
            "<a href=\"u\">Hans</a>",
            "<!-- c -->",
            "&amp;",
            "\n",
        ],
        block: &["</p><p>", "<br>", "<pre>c</pre>"],
    },
    Format {
        id: "rst",
        document: "%\n",
        inline: &[
            "``c``",
            ":math:`x`",
            "*Hans*",
            "`Hans <https://e.com>`_",
            "[1]_",
            "|sub|",
        ],
        block: &["\n\n"],
    },
    Format {
        id: "org",
        document: "%\n",
        inline: &[
            "~c~",
            "$x$",
            "/Hans/",
            "[[https://e.com][Hans]]",
            "[fn:1]",
            "[cite:@k]",
        ],
        // A comment line ends a paragraph in Org.
        block: &["\n\n", "\n# c\n"],
    },
    Format {
        id: "forester",
        document: "\\p{%}\n",
        inline: &[
            "\\code{c}",
            "#{x}",
            "\\em{Hans}",
            "[Hans](x-0001)",
            "[[x-0001]]",
            "% c\n",
        ],
        block: &["}\n\\p{"],
    },
    Format {
        id: "bibtex",
        document: "@article{a,\n  abstract = {%}\n}\n",
        inline: &["$x$", "{Hans}", "\\emph{Hans}"],
        block: &[],
    },
];

/// Whether both halves of `before between after` are in one range.
fn is_one_range(format: &Format, between: &str) -> bool {
    let paragraph = format!("Said before{between}Karl said.");
    let text = format.document.replacen('%', &paragraph, 1);
    let language = lang_check::languages::resolve_ts_language(format.id);
    let ranges = ProseExtractor::new(language)
        .and_then(|mut e| e.extract(&text, format.id, &LatexExtras::default()))
        .expect("it extracts");
    let holds = |needle: &str| {
        let at = text.find(needle).expect("it is in the document");
        ranges
            .iter()
            .position(|r| r.start_byte <= at && at + needle.len() <= r.end_byte)
            .unwrap_or_else(|| panic!("{}: {needle:?} is not checked in {text:?}", format.id))
    };
    holds("Said before") == holds("Karl said.")
}

#[test]
fn inline_markup_does_not_cut_a_sentence() {
    let mut cut = Vec::new();
    for format in FORMATS {
        for inline in format.inline {
            if !is_one_range(format, &format!(" {inline} ")) {
                cut.push((format.id, *inline));
            }
        }
    }
    assert!(cut.is_empty(), "{cut:?}");
}

#[test]
fn blocks_end_a_sentence() {
    let mut joined = Vec::new();
    for format in FORMATS {
        for block in format.block {
            if is_one_range(format, block) {
                joined.push((format.id, *block));
            }
        }
    }
    assert!(joined.is_empty(), "{joined:?}");
}
