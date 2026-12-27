use tree_sitter::Node;

use super::{ProseRange, shared::child_of_kind};

/// Node types that should be skipped entirely (no prose inside).
const SKIP_NODES: &[&str] = &[
    "drawer",    // :PROPERTIES: ... :END:
    "latex_env", // \begin{equation} ... \end{equation}
    "comment",   // # comment lines
];

/// `#+begin_…` blocks whose contents are prose rather than code or data.
const PROSE_BLOCKS: &[&str] = &["quote", "verse", "abstract"];

/// `#+KEY:` directives whose value is rendered prose rather than a setting.
///
/// Compared case-insensitively — Org accepts `#+title:` and `#+TITLE:` alike.
const PROSE_DIRECTIVES: &[&str] = &["TITLE", "SUBTITLE", "CAPTION", "DESCRIPTION"];

/// Extract prose ranges from an Org mode AST.
///
/// Walks the tree collecting `paragraph` and heading `item` nodes as prose,
/// plus the parts of a structured node that render as text: the contents of a
/// quote or verse block, table cells, footnote definitions and the value of a
/// `#+TITLE:`-style directive. Code blocks, drawers, LaTeX environments and
/// comments are skipped.
pub fn extract(text: &str, root: Node) -> Vec<ProseRange> {
    let mut ranges = Vec::new();
    collect_prose(root, text, &mut ranges);
    ranges
}

/// Recursively collect prose ranges from the AST.
fn collect_prose(node: Node, text: &str, out: &mut Vec<ProseRange>) {
    let kind = node.kind();

    // Skip non-prose subtrees entirely
    if SKIP_NODES.contains(&kind) {
        return;
    }

    match kind {
        // Paragraph nodes contain prose text
        "paragraph" => {
            push_trimmed(node, text, out);
            return;
        }
        // `#+begin_quote` and friends wrap prose; `#+begin_src` wraps code.
        "block" => {
            let name = child_of_kind(node, "expr").map(|n| &text[n.byte_range()]);
            if name.is_some_and(|name| PROSE_BLOCKS.contains(&name))
                && let Some(contents) = child_of_kind(node, "contents")
            {
                push_trimmed(contents, text, out);
            }
            return;
        }
        // `[fn:1] The footnote text.` — the label is not prose, the body is.
        "fndef" => {
            if let Some(description) = child_of_kind(node, "description") {
                push_trimmed(description, text, out);
            }
            return;
        }
        // `#+TITLE: …` renders; `#+OPTIONS: …` does not.
        "directive" => {
            let key = child_of_kind(node, "expr").map(|n| text[n.byte_range()].to_uppercase());
            if key.is_some_and(|key| PROSE_DIRECTIVES.contains(&key.as_str()))
                && let Some(value) = child_of_kind(node, "value")
            {
                push_trimmed(value, text, out);
            }
            return;
        }
        // A table is a grid of cells, and each cell holds prose.
        "cell" => {
            if let Some(contents) = child_of_kind(node, "contents") {
                push_trimmed(contents, text, out);
            }
            return;
        }
        _ => {}
    }

    // Heading item nodes contain the heading text
    if kind == "item"
        && let Some(parent) = node.parent()
        && parent.kind() == "headline"
    {
        let start = node.start_byte();
        let end = node.end_byte();
        if start < end {
            out.push(ProseRange {
                start_byte: start,
                end_byte: end,
                exclusions: inline_markup(&text[start..end], start),
                language: None,
                language_span: None,
                signs: Vec::new(),
                format: None,
            });
        }
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_prose(child, text, out);
    }
}

/// Emit `node` as a prose range with its trailing newlines trimmed off.
fn push_trimmed(node: Node, text: &str, out: &mut Vec<ProseRange>) {
    let start = node.start_byte();
    let mut end = node.end_byte();
    while end > start && text.as_bytes()[end - 1] == b'\n' {
        end -= 1;
    }
    if start < end {
        out.push(ProseRange {
            start_byte: start,
            end_byte: end,
            exclusions: inline_markup(&text[start..end], start),
            language: None,
            language_span: None,
            signs: Vec::new(),
            format: None,
        });
    }
}

/// What is not prose in the inline markup of `prose`, which starts at byte `base`
/// of the document, in order: verbatim text and code, the target of a link, and
/// the label of a footnote reference.
fn inline_markup(prose: &str, base: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut in_description = false;
    while let Some(found) = prose[at..].find(['=', '~', '[', ']']) {
        at += found;
        if in_description && prose[at..].starts_with("]]") {
            in_description = false;
            out.push((base + at, base + at + 2));
            at += 2;
            continue;
        }
        let len = verbatim(prose, at)
            .or_else(|| link_target(&prose[at..]))
            .or_else(|| footnote_label(&prose[at..]));
        if let Some(len) = len {
            out.push((base + at, base + at + len));
            in_description |= prose[at..at + len].ends_with("][");
        }
        at += len.unwrap_or(1);
    }
    out
}

/// The length of the `=verbatim=` or `~code~` that opens at `at`, by the borders
/// Org asks of emphasis (Org manual, "Emphasis and Monospace"; `org-emphasis-regexp-components`),
/// so that the signs in `a = b` and `~5` are only signs. Within one line.
fn verbatim(prose: &str, at: usize) -> Option<usize> {
    let marker = prose[at..].chars().next().filter(|c| "=~".contains(*c))?;
    let opens = prose[..at]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || "-('\"{".contains(c));
    let inner = prose[at + 1..].lines().next()?;
    if !opens || inner.starts_with(char::is_whitespace) {
        return None;
    }
    inner
        .match_indices(marker)
        .find(|&(close, _)| {
            close > 0
                && !inner[..close].ends_with(char::is_whitespace)
                && inner[close + 1..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || "-.,;:!?'\")}\\[".contains(c))
        })
        .map(|(close, _)| close + 2)
}

/// The length of what is not prose at the start of a link: all of `[[target]]`, and of
/// `[[target][description]]` what comes before the description.
fn link_target(markup: &str) -> Option<usize> {
    let target = markup.strip_prefix("[[")?;
    let end = target.find([']', '\n'])?;
    let closed = target[end..].starts_with("]]") || target[end..].starts_with("][");
    closed.then_some("[[".len() + end + "]]".len())
}

/// The length of the label of a footnote reference: all of `[fn:1]`, but of
/// `[fn:1: a note]` or `[fn:: a note]`, which hold the note itself, only what comes
/// before it.
fn footnote_label(markup: &str) -> Option<usize> {
    let label = markup.strip_prefix("[fn:")?;
    let end = label.find([':', ']', '[', '\n', ' '])?;
    matches!(label.as_bytes()[end], b':' | b']').then_some("[fn:".len() + end + 1)
}

#[cfg(test)]
mod tests {
    use crate::prose::ExtractOptions;
    use crate::prose::ProseExtractor;
    use anyhow::Result;

    fn org_extractor() -> Result<ProseExtractor> {
        let language: tree_sitter::Language = crate::grammars::ORG.into();
        ProseExtractor::new(language)
    }

    #[test]
    fn test_org_basic_extraction() -> Result<()> {
        let mut extractor = org_extractor()?;
        let text = "* Introduction\n\nThis is a paragraph.\n";
        let ranges = extractor.extract(text, "org", &ExtractOptions::default())?;
        let all_prose: String = ranges.iter().map(|r| r.extract_text(text)).collect();

        assert!(
            all_prose.contains("Introduction"),
            "Heading should be extracted, got: {all_prose:?}"
        );
        assert!(
            all_prose.contains("This is a paragraph"),
            "Paragraph should be extracted, got: {all_prose:?}"
        );

        Ok(())
    }

    fn prose_of(text: &str) -> Result<String> {
        let mut extractor = org_extractor()?;
        let ranges = extractor.extract(text, "org", &ExtractOptions::default())?;
        Ok(ranges
            .iter()
            .map(|r| r.extract_text(text).into_owned())
            .collect::<Vec<_>>()
            .join("\n"))
    }

    #[test]
    fn test_org_quote_block_extracted() -> Result<()> {
        let text = "\
#+begin_quote
A quoted paragraph.
#+end_quote

#+begin_src rust
fn code_here() {}
#+end_src
";
        let prose = prose_of(text)?;
        assert!(prose.contains("A quoted paragraph."), "{prose:?}");
        assert!(!prose.contains("code_here"), "{prose:?}");
        Ok(())
    }

    #[test]
    fn test_org_table_cells_extracted() -> Result<()> {
        let prose = prose_of("| First cell | Second cell |\n")?;
        assert!(prose.contains("First cell"), "{prose:?}");
        assert!(prose.contains("Second cell"), "{prose:?}");
        Ok(())
    }

    #[test]
    fn a_footnote_reference_is_not_prose_and_a_note_written_in_place_is() -> Result<()> {
        for (org, read) in [
            (
                "One[fn:1] two[fn:a-name] three.",
                "One       two            three.",
            ),
            ("One[fn:: a note] two.", "One      a note  two."),
            ("One[fn:x: a note] two.", "One       a note  two."),
            ("* One[fn:1]", "One      "),
            ("One [fn: two.", "One [fn: two."),
        ] {
            assert_eq!(
                prose_of(&format!("{org}\n"))?.trim_end(),
                read.trim_end(),
                "{org}"
            );
        }
        Ok(())
    }

    #[test]
    fn test_org_footnote_definition_extracted() -> Result<()> {
        let prose = prose_of("[fn:1] The text of the footnote.\n")?;
        assert!(prose.contains("The text of the footnote."), "{prose:?}");
        assert!(!prose.contains("fn:1"), "{prose:?}");
        Ok(())
    }

    #[test]
    fn test_org_prose_directives_extracted() -> Result<()> {
        let text = "#+title: The document title\n#+options: toc:nil num:t\n";
        let prose = prose_of(text)?;
        assert!(prose.contains("The document title"), "{prose:?}");
        assert!(!prose.contains("toc:nil"), "{prose:?}");
        assert!(!prose.contains("#+"), "{prose:?}");
        Ok(())
    }

    #[test]
    fn test_org_code_block_excluded() -> Result<()> {
        let mut extractor = org_extractor()?;
        let text =
            "Some text.\n\n#+begin_src python\ndef hello():\n    pass\n#+end_src\n\nMore text.\n";
        let ranges = extractor.extract(text, "org", &ExtractOptions::default())?;
        let all_prose: String = ranges.iter().map(|r| r.extract_text(text)).collect();

        assert!(
            all_prose.contains("Some text"),
            "Paragraph before code should be extracted, got: {all_prose:?}"
        );
        assert!(
            all_prose.contains("More text"),
            "Paragraph after code should be extracted, got: {all_prose:?}"
        );
        assert!(
            !all_prose.contains("def hello"),
            "Code block content should not be in prose, got: {all_prose:?}"
        );

        Ok(())
    }

    #[test]
    fn test_org_drawer_excluded() -> Result<()> {
        let mut extractor = org_extractor()?;
        let text = "* Heading\n\n:PROPERTIES:\n:ID: some-id\n:END:\n\nSome prose.\n";
        let ranges = extractor.extract(text, "org", &ExtractOptions::default())?;
        let all_prose: String = ranges.iter().map(|r| r.extract_text(text)).collect();

        assert!(
            all_prose.contains("Some prose"),
            "Paragraph should be extracted, got: {all_prose:?}"
        );
        assert!(
            !all_prose.contains("some-id"),
            "Drawer content should not be in prose, got: {all_prose:?}"
        );

        Ok(())
    }

    #[test]
    fn test_org_list_items_extracted() -> Result<()> {
        let mut extractor = org_extractor()?;
        let text = "- First item\n- Second item\n";
        let ranges = extractor.extract(text, "org", &ExtractOptions::default())?;
        let all_prose: String = ranges.iter().map(|r| r.extract_text(text)).collect();

        assert!(
            all_prose.contains("First item"),
            "List items should be extracted, got: {all_prose:?}"
        );
        assert!(
            all_prose.contains("Second item"),
            "List items should be extracted, got: {all_prose:?}"
        );

        Ok(())
    }

    #[test]
    fn test_org_latex_env_excluded() -> Result<()> {
        let mut extractor = org_extractor()?;
        let text = "Before math.\n\n\\begin{equation}\nE = mc^2\n\\end{equation}\n\nAfter math.\n";
        let ranges = extractor.extract(text, "org", &ExtractOptions::default())?;
        let all_prose: String = ranges.iter().map(|r| r.extract_text(text)).collect();

        assert!(
            all_prose.contains("Before math"),
            "Paragraph before LaTeX should be extracted, got: {all_prose:?}"
        );
        assert!(
            all_prose.contains("After math"),
            "Paragraph after LaTeX should be extracted, got: {all_prose:?}"
        );
        assert!(
            !all_prose.contains("mc^2"),
            "LaTeX env content should not be in prose, got: {all_prose:?}"
        );

        Ok(())
    }

    #[test]
    fn verbatim_text_and_link_targets_are_not_prose() {
        let skipped = |prose: &str| -> Vec<String> {
            super::inline_markup(prose, 0)
                .into_iter()
                .map(|(start, end)| prose[start..end].to_string())
                .collect()
        };
        assert_eq!(
            skipped("Run ~cargo test~, set (=a=b=) or =é=."),
            ["~cargo test~", "=a=b=", "=é="]
        );
        assert_eq!(
            skipped("See [[https://x.org/~me/a=b][the page]] and [[file:a.org]] now[fn:1]."),
            [
                "[[https://x.org/~me/a=b][",
                "]]",
                "[[file:a.org]]",
                "[fn:1]"
            ]
        );
        for plain in [
            "a = b = c",
            "about ~5 or ~6 of",
            "x=1 y=2",
            "[1] [[open",
            "= a =",
        ] {
            assert!(skipped(plain).is_empty(), "{plain}: {:?}", skipped(plain));
        }
    }
}
