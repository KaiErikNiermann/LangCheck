use tree_sitter::Node;

use super::sentence::{Delimiters, Sentences};
use super::shared::child_of_kind;
use super::typst_calls::{Calls, Placement, TypstExtras, is_inline_math};
use super::{LanguageSpan, ProseRange};

/// Node types whose own text is never prose.
///
/// Skipping one does not skip the content blocks (`[...]`) nested inside it:
/// `#columns(2)[...]`, `#align(center)[...]` and every other call that wraps
/// markup parses as a `code` node, and the markup in those brackets is prose.
/// See [`Walk::collect_nested_content`]; the kinds that are opaque all the way down
/// are listed in [`OPAQUE_NODES`].
const SKIP_NODES: &[&str] = &[
    "raw_blck",  // ```code blocks```
    "raw_span",  // `inline code`
    "math",      // $math$ and $ display math $
    "code",      // #code expressions
    "comment",   // // and /* */ comments
    "set",       // set rules
    "show",      // show rules
    "let",       // let bindings
    "import",    // import statements
    "include",   // include statements
    "label",     // <label>
    "ref",       // @reference
    "url",       // https://...
    "escape",    // \n, \u{...}
    "linebreak", // \  (trailing backslash)
];

/// Skipped node types that hold no prose at any depth.
///
/// Unlike the rest of [`SKIP_NODES`], these are not searched for nested
/// content blocks — a `[...]` inside raw text, a comment or a formula is part
/// of that construct, not markup to check.
const OPAQUE_NODES: &[&str] = &[
    "raw_blck",
    "raw_span",
    "math",
    "comment",
    "label",
    "ref",
    "url",
    "escape",
    "linebreak",
];

/// Skipped nodes that stand inside a sentence, which goes on after them.
///
/// Inline math is one too, but the `math` node is also display math; see
/// [`is_inline_math`]. For calls, see [`super::typst_calls`].
const INLINE_NODES: &[&str] = &[
    "raw_span",
    "comment",
    "label",
    "ref",
    "url",
    "escape",
    "linebreak",
];

/// Extract prose ranges from a Typst AST.
///
/// Collects text from paragraphs, headings, and list items while
/// skipping code blocks, math, set/show rules, imports, and other
/// non-prose elements. Inline markup (emphasis, strong) is bridged, and so is
/// what stands inside a sentence: a reference, a comment, inline math, and a call
/// that is judged to be part of it (see [`super::typst_calls`]).
///
/// The text of a footnote is a range of its own, inside the range of the
/// sentence that carries it, which has it as an exclusion.
pub fn extract(text: &str, root: Node, extras: TypstExtras) -> Vec<ProseRange> {
    let calls = Calls::new(text, root, extras);
    let mut walk = Walk::new(&calls);
    walk.collect_prose(root, None);
    walk.out.finish()
}

/// Typst's inline markup and quotes, which the grammar leaves between text nodes.
///
/// Left in the checked text, `_réception_` reaches `LanguageTool` as one token
/// and comes back as a French misspelling. Excluded, the emphasis is invisible
/// to the engine and the sentence still reads as one sentence.
///
/// Quotes and apostrophes are kept. Typst parses `n'est` as two text nodes
/// around a smart quote, so the apostrophe arrives here as a gap — and
/// excluding it would hand the engine `n est`, breaking every French
/// contraction in the document.
const DELIMITERS: Delimiters = Delimiters {
    excluded: &['*', '_', '`'],
    kept: &['/', '"', '\''],
};

/// The walk over one document, or over one footnote in it.
struct Walk<'c, 't> {
    calls: &'c Calls<'t>,
    /// The content blocks the sentence being read runs through; see [`Calls::placement`].
    scopes: Vec<usize>,
    out: Sentences<'t>,
}

impl<'c, 't> Walk<'c, 't> {
    fn new(calls: &'c Calls<'t>) -> Self {
        Self {
            calls,
            scopes: vec![0],
            out: Sentences::new(calls.text, DELIMITERS),
        }
    }

    /// Recursively collect prose ranges from the AST.
    ///
    /// `lang` is the natural language in force here, from the nearest enclosing
    /// `#set text(lang: …)` or `#text(lang: …)[…]`. Typst scopes both lexically,
    /// so it is threaded down the walk and reset by each content block that
    /// declares its own.
    fn collect_prose(&mut self, node: Node, lang: Option<&Declared>) {
        let kind = node.kind();

        if SKIP_NODES.contains(&kind) {
            if INLINE_NODES.contains(&kind) || is_inline_math(node, self.calls.text) {
                self.out.skip(node.start_byte(), node.end_byte());
            } else if !OPAQUE_NODES.contains(&kind) {
                self.collect_code(node, lang);
            }
            return;
        }

        // Text leaf nodes are the primary prose content
        if kind == "text" {
            let language = lang.map(|d| (d.tag.as_str(), d.span));
            // A comment after a word is inside the word's text node, and so is an escape.
            let mut at = node.start_byte();
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                let (start, end) = (child.start_byte(), child.end_byte());
                let skipped = match child.kind() {
                    "comment" => end,
                    // The backslash: `AT\&T` is shown as `AT&T`.
                    "escape" => start + 1,
                    _ => continue,
                };
                self.out.text(at, start, language);
                match escaped_char(&self.calls.text[start..end]) {
                    Some(shown) if child.kind() == "escape" => {
                        self.out.escaped(start, end, shown);
                        at = end;
                    }
                    _ => {
                        self.out.skip(start, skipped);
                        at = skipped;
                    }
                }
            }
            self.out.text(at, node.end_byte(), language);
            return;
        }

        if kind == "shorthand" {
            let (start, end) = (node.start_byte(), node.end_byte());
            let language = lang.map(|d| (d.tag.as_str(), d.span));
            match &self.calls.text[start..end] {
                "~" => self.out.sign(start, end, Some('\u{a0}'), language),
                "--" => self.out.sign(start, end, Some('\u{2013}'), language),
                "---" => self.out.sign(start, end, Some('\u{2014}'), language),
                "..." => self.out.sign(start, end, None, language),
                // `-?`, a place to break a word.
                _ => self.out.skip(start, end),
            }
            return;
        }

        // Heading text: extract the text content, skip the # markers
        if kind == "heading" {
            self.out.end_block();
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                self.collect_prose(child, lang);
            }
            self.out.end_block();
            return;
        }

        // Recurse into children for container nodes. A `#set text(lang: …)` applies
        // to its later siblings, so the walk carries it forward from where it sits.
        let mut declared: Option<Declared> = None;
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if let Some(found) = set_rule_language(child, self.calls.text) {
                declared = Some(found);
            }
            self.collect_prose(child, declared.as_ref().or(lang));
        }
    }

    /// Collect the prose in a `code` node, noting where its call stands in a sentence.
    fn collect_code(&mut self, node: Node, lang: Option<&Declared>) {
        let (start, end) = (node.start_byte(), node.end_byte());
        match self.calls.placement(node, &self.scopes) {
            Placement::Aside => {
                let mut aside = Walk::new(self.calls);
                aside.collect_nested_content(node, lang, false);
                self.out.aside(start, end, aside.out);
            }
            // `#highlight[` and `]` around the content, which is part of the sentence.
            Placement::Around(content) => {
                self.out.skip(start, content.start);
                self.collect_nested_content(node, lang, true);
                self.out.skip(content.end, end);
            }
            Placement::Inline => self.out.skip(start, end),
            Placement::Apart => self.collect_nested_content(node, lang, false),
        }
    }

    /// Collect prose from content blocks nested inside a skipped code subtree.
    ///
    /// A call such as `#figure(caption: [A caption.])[Body text.]` parses as
    /// `code -> call -> (ident, group, content)`, so the prose only becomes
    /// reachable by descending past the skipped `code` node. Everything that is
    /// not a content block — idents, numbers, strings, argument names — stays
    /// skipped, and [`OPAQUE_NODES`] subtrees are not descended into at all.
    ///
    /// `in_sentence` says that the content goes on the sentence around the call.
    fn collect_nested_content(&mut self, node: Node, lang: Option<&Declared>, in_sentence: bool) {
        // `#text(lang: "en")[…]` parses as a `call` whose head is the `text` call
        // and whose body is the sibling `content`, so the language is read off the
        // node whose children are being walked.
        let declared = call_language(node, self.calls.text);
        let scope = declared.as_ref().or(lang);
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            let kind = child.kind();
            if kind == "content" {
                let outer = self.scopes.clone();
                if !in_sentence {
                    self.scopes.clear();
                }
                self.scopes.push(child.start_byte());
                self.collect_prose(child, scope);
                self.scopes = outer;
            } else if !OPAQUE_NODES.contains(&kind) {
                self.collect_nested_content(child, scope, in_sentence);
            }
        }
    }
}

/// The character of an escape by its number, `\u{e9}`.
fn escaped_char(escape: &str) -> Option<char> {
    let number = escape.strip_prefix("\\u{")?.strip_suffix('}')?;
    u32::from_str_radix(number, 16)
        .ok()
        .and_then(char::from_u32)
}

/// A language Typst declared, and where it said so.
///
/// The span is what an unchecked-language report is placed on: a `#set
/// text(lang: "he")` is the thing to change, and the prose under it is only
/// where the consequence shows.
struct Declared {
    tag: String,
    span: LanguageSpan,
}

/// The BCP-47 tag a `text(…)` call names, if it names one.
///
/// Typst spells the natural language `lang: "de"` with an optional
/// `region: "CH"`, which is the same information as `de-CH` — so a document
/// that already declares its language for hyphenation and quotation marks
/// declares it for the checker too, with no second annotation to keep in sync.
/// Only `text` is read: `lang` means something else on `#set page` and friends.
fn call_language(node: Node, text: &str) -> Option<Declared> {
    let call = child_of_kind(node, "call")?;
    let (tag, tag_end) = text_call_language(call, text)?;
    Some(Declared {
        tag,
        span: LanguageSpan {
            report: (call.start_byte(), call.end_byte()),
            tag_end: Some(tag_end),
        },
    })
}

/// The tag named by `#set text(…)`, if `node` is that set rule.
///
/// `#set text(lang: "fr")` parses as `code -> set -> call`, so the rule is one
/// level below the `code` node the walk hands over.
fn set_rule_language(node: Node, text: &str) -> Option<Declared> {
    let set = child_of_kind(node, "set")?;
    let call = child_of_kind(set, "call")?;
    let (tag, tag_end) = text_call_language(call, text)?;
    // The whole `#set text(lang: "de")`, not just the tag: that is the line a
    // reader changes when nothing can read the language it names.
    Some(Declared {
        tag,
        span: LanguageSpan {
            report: (node.start_byte(), node.end_byte()),
            tag_end: Some(tag_end),
        },
    })
}

/// Read `lang:` and `region:` off a `text(…)` call node, with the byte just
/// past the `lang` value.
fn text_call_language(call: Node, text: &str) -> Option<(String, usize)> {
    if &text[child_of_kind(call, "ident")?.byte_range()] != "text" {
        return None;
    }
    let group = child_of_kind(call, "group")?;
    let (lang, lang_end) = tagged_string(group, text, "lang")?;
    let tag = tagged_string(group, text, "region").map_or_else(
        || lang.to_string(),
        |(region, _)| format!("{lang}-{region}"),
    );
    Some((tag, lang_end))
}

/// The string value of `name:` inside an argument `group`, and the byte just
/// past it (before the closing quote).
fn tagged_string<'a>(group: Node, text: &'a str, name: &str) -> Option<(&'a str, usize)> {
    let mut cursor = group.walk();
    for tagged in group.children(&mut cursor) {
        if tagged.kind() != "tagged" {
            continue;
        }
        let mut inner = tagged.walk();
        let mut key = None;
        let mut value = None;
        for part in tagged.children(&mut inner) {
            match part.kind() {
                "ident" if key.is_none() => key = Some(part),
                "string" if value.is_none() => value = Some(part),
                _ => {}
            }
        }
        if key.is_some_and(|k| &text[k.byte_range()] == name)
            && let Some(value) = value
        {
            // The node spans the quotes; the value is what sits between them.
            let unquoted = text[value.byte_range()]
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))?;
            return Some((unquoted, value.end_byte() - 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::prose::ExtractOptions;
    use crate::prose::ProseExtractor;
    use anyhow::Result;

    fn typst_extractor() -> Result<ProseExtractor> {
        let language: tree_sitter::Language = crate::grammars::TYPST.into();
        ProseExtractor::new(language)
    }

    fn extract_all_prose(text: &str) -> Result<String> {
        let mut extractor = typst_extractor()?;
        let ranges = extractor.extract(text, "typst", &ExtractOptions::default())?;
        Ok(ranges.iter().map(|r| r.extract_text(text)).collect())
    }

    #[test]
    fn basic_paragraph() -> Result<()> {
        let prose = extract_all_prose("This is a simple paragraph.\n")?;
        assert!(
            prose.contains("This is a simple paragraph"),
            "got: {prose:?}"
        );
        Ok(())
    }

    #[test]
    fn heading_extracted() -> Result<()> {
        let prose = extract_all_prose("= Introduction\n\nSome text.\n")?;
        assert!(prose.contains("Introduction"), "got: {prose:?}");
        assert!(prose.contains("Some text"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn emphasis_bridged() -> Result<()> {
        let prose = extract_all_prose("This is _emphasized_ text.\n")?;
        assert!(
            prose.contains("This is") && prose.contains("text"),
            "Emphasis should bridge, got: {prose:?}"
        );
        Ok(())
    }

    #[test]
    fn strong_bridged() -> Result<()> {
        let prose = extract_all_prose("This is *strong* text.\n")?;
        assert!(
            prose.contains("This is") && prose.contains("text"),
            "Strong should bridge, got: {prose:?}"
        );
        Ok(())
    }

    #[test]
    fn code_block_excluded() -> Result<()> {
        let text = "Before code.\n\n```rust\nfn main() {}\n```\n\nAfter code.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Before code"), "got: {prose:?}");
        assert!(prose.contains("After code"), "got: {prose:?}");
        assert!(!prose.contains("fn main"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn inline_code_excluded() -> Result<()> {
        let prose = extract_all_prose("Use the `println` macro.\n")?;
        assert!(prose.contains("Use the"), "got: {prose:?}");
        assert!(prose.contains("macro"), "got: {prose:?}");
        assert!(!prose.contains("println"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn math_excluded() -> Result<()> {
        let prose = extract_all_prose("The formula $E = m c^2$ is famous.\n")?;
        assert!(prose.contains("The formula"), "got: {prose:?}");
        assert!(prose.contains("is famous"), "got: {prose:?}");
        assert!(!prose.contains("E = m"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn display_math_excluded() -> Result<()> {
        let text = "Before math.\n\n$ E = m c^2 $\n\nAfter math.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Before math"), "got: {prose:?}");
        assert!(prose.contains("After math"), "got: {prose:?}");
        assert!(!prose.contains("E = m"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn set_rule_excluded() -> Result<()> {
        let text = "#set text(size: 12pt)\n\nSome prose.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Some prose"), "got: {prose:?}");
        assert!(!prose.contains("12pt"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn show_rule_excluded() -> Result<()> {
        let text = "#show heading: set text(blue)\n\nSome prose.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Some prose"), "got: {prose:?}");
        assert!(!prose.contains("blue"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn import_excluded() -> Result<()> {
        let text = "#import \"template.typ\": *\n\nSome prose.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Some prose"), "got: {prose:?}");
        assert!(!prose.contains("template"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn comment_excluded() -> Result<()> {
        let text = "Some text. // this is a comment\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Some text"), "got: {prose:?}");
        assert!(!prose.contains("this is a comment"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn label_and_ref_excluded() -> Result<()> {
        let text = "= Introduction <intro>\n\nSee @intro for details.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Introduction"), "got: {prose:?}");
        assert!(prose.contains("See"), "got: {prose:?}");
        assert!(prose.contains("for details"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn list_items_extracted() -> Result<()> {
        let text = "- First item\n- Second item\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("First item"), "got: {prose:?}");
        assert!(prose.contains("Second item"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn numbered_list_extracted() -> Result<()> {
        let text = "+ One\n+ Two\n+ Three\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("One"), "got: {prose:?}");
        assert!(prose.contains("Two"), "got: {prose:?}");
        assert!(prose.contains("Three"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn paragraph_break_splits_ranges() -> Result<()> {
        let mut extractor = typst_extractor()?;
        let text = "First paragraph.\n\nSecond paragraph.\n";
        let ranges = extractor.extract(text, "typst", &ExtractOptions::default())?;
        assert!(
            ranges.len() >= 2,
            "Paragraph break should create separate ranges, got {} ranges",
            ranges.len()
        );
        Ok(())
    }

    #[test]
    fn function_call_content_extracted() -> Result<()> {
        let text = "Some text #box[inner prose] more text.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Some text"), "got: {prose:?}");
        assert!(prose.contains("inner prose"), "got: {prose:?}");
        assert!(prose.contains("more text"), "got: {prose:?}");
        assert!(!prose.contains("box"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn block_call_content_extracted() -> Result<()> {
        let text = "#columns(2)[\n  This is some text, and it is checked.\n]\n";
        let prose = extract_all_prose(text)?;
        assert!(
            prose.contains("This is some text, and it is checked."),
            "got: {prose:?}"
        );
        assert!(!prose.contains("columns"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn nested_call_content_extracted() -> Result<()> {
        let text = "#align(center)[#emph[Deeply nested prose.]]\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Deeply nested prose."), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn named_argument_content_extracted() -> Result<()> {
        let text = "#figure(caption: [A caption sentence.])[Body sentence.]\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("A caption sentence."), "got: {prose:?}");
        assert!(prose.contains("Body sentence."), "got: {prose:?}");
        assert!(!prose.contains("caption:"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn call_arguments_still_excluded() -> Result<()> {
        let text = "#text(size: 9pt, fill: blue)[Styled prose.]\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Styled prose."), "got: {prose:?}");
        assert!(!prose.contains("9pt"), "got: {prose:?}");
        assert!(!prose.contains("blue"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn raw_inside_content_excluded() -> Result<()> {
        let text = "#box[Prose with `code_token` inside.]\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Prose with"), "got: {prose:?}");
        assert!(prose.contains("inside"), "got: {prose:?}");
        assert!(!prose.contains("code_token"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn content_in_show_rule_extracted() -> Result<()> {
        let text = "#show: template.with(title: [A rendered title.])\n\nBody prose.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("A rendered title."), "got: {prose:?}");
        assert!(prose.contains("Body prose."), "got: {prose:?}");
        assert!(!prose.contains("template"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn multiple_headings() -> Result<()> {
        let text = "= Chapter One\n\nText one.\n\n== Section A\n\nText two.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Chapter One"), "got: {prose:?}");
        assert!(prose.contains("Text one"), "got: {prose:?}");
        assert!(prose.contains("Section A"), "got: {prose:?}");
        assert!(prose.contains("Text two"), "got: {prose:?}");
        Ok(())
    }

    // --- Edge case tests ---

    #[test]
    fn nested_emphasis_in_strong() -> Result<()> {
        let prose = extract_all_prose("This is *strongly _emphasized_ text* here.\n")?;
        assert!(prose.contains("This is"), "got: {prose:?}");
        assert!(prose.contains("here"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn unicode_text() -> Result<()> {
        let prose = extract_all_prose("Dies ist ein Beispiel mit Umlauten: ä, ö, ü.\n")?;
        assert!(prose.contains("Umlauten"), "got: {prose:?}");
        assert!(prose.contains("ä"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn cjk_text() -> Result<()> {
        let prose = extract_all_prose("这是一个中文段落。\n")?;
        assert!(prose.contains("中文"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn mixed_prose_and_code_same_line() -> Result<()> {
        let prose = extract_all_prose("Before `code` middle `more` after.\n")?;
        assert!(prose.contains("Before"), "got: {prose:?}");
        assert!(prose.contains("after"), "got: {prose:?}");
        assert!(
            !prose.contains("code"),
            "code should be excluded, got: {prose:?}"
        );
        assert!(
            !prose.contains("more"),
            "code should be excluded, got: {prose:?}"
        );
        Ok(())
    }

    #[test]
    fn multiline_line_comments_excluded() -> Result<()> {
        let text = "Before.\n// first comment\n// second comment\nAfter.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Before"), "got: {prose:?}");
        assert!(prose.contains("After"), "got: {prose:?}");
        assert!(!prose.contains("first comment"), "got: {prose:?}");
        assert!(!prose.contains("second comment"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn let_binding_excluded() -> Result<()> {
        let text = "#let x = 42\n\nSome prose.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Some prose"), "got: {prose:?}");
        assert!(!prose.contains("42"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn include_excluded() -> Result<()> {
        let text = "#include \"chapter.typ\"\n\nSome prose.\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Some prose"), "got: {prose:?}");
        assert!(!prose.contains("chapter"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn term_list_extracted() -> Result<()> {
        let text = "/ Term: Definition here\n/ Another: Second definition\n";
        let prose = extract_all_prose(text)?;
        assert!(prose.contains("Definition here"), "got: {prose:?}");
        assert!(prose.contains("Second definition"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn url_excluded() -> Result<()> {
        let prose = extract_all_prose("Visit https://example.com for details.\n")?;
        assert!(prose.contains("Visit"), "got: {prose:?}");
        assert!(prose.contains("for details"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn empty_document() -> Result<()> {
        let mut extractor = typst_extractor()?;
        let ranges = extractor.extract("", "typst", &ExtractOptions::default())?;
        assert!(ranges.is_empty(), "Empty doc should produce no ranges");
        Ok(())
    }

    #[test]
    fn only_code_no_prose() -> Result<()> {
        let text = "#set text(size: 12pt)\n#show heading: set text(blue)\n#let x = 1\n";
        let prose = extract_all_prose(text)?;
        assert!(
            prose.trim().is_empty(),
            "Only code should produce no prose, got: {prose:?}"
        );
        Ok(())
    }

    #[test]
    fn heading_with_emphasis() -> Result<()> {
        let prose = extract_all_prose("= A _very_ important heading\n\nBody.\n")?;
        assert!(prose.contains("important heading"), "got: {prose:?}");
        assert!(prose.contains("Body"), "got: {prose:?}");
        Ok(())
    }

    #[test]
    fn multiple_math_inline() -> Result<()> {
        let prose = extract_all_prose("We have $a$ and $b$ as variables.\n")?;
        assert!(prose.contains("We have"), "got: {prose:?}");
        assert!(prose.contains("as variables"), "got: {prose:?}");
        Ok(())
    }

    /// `(prose, the language it was tagged with)` for every extracted range.
    fn extract_with_languages(text: &str) -> Result<Vec<(String, Option<String>)>> {
        let mut extractor = typst_extractor()?;
        Ok(extractor
            .extract(text, "typst", &ExtractOptions::default())?
            .iter()
            .map(|r| (r.extract_text(text).into_owned(), r.language.clone()))
            .collect())
    }

    #[test]
    fn prose_without_a_declaration_carries_no_language() -> Result<()> {
        let ranges = extract_with_languages("Just a paragraph.\n")?;
        assert_eq!(ranges[0].1, None);
        Ok(())
    }

    #[test]
    fn a_text_call_scopes_its_language_to_its_content() -> Result<()> {
        let ranges = extract_with_languages(
            "Du texte en francais.\n\n#text(lang: \"en\")[An English aside.]\n\nEncore du francais.\n",
        )?;
        let tagged: Vec<_> = ranges.iter().map(|(_, lang)| lang.as_deref()).collect();
        assert_eq!(tagged, vec![None, Some("en"), None]);
        Ok(())
    }

    /// What precedes each tagged range's `tag_end`, which should stop right
    /// after the language subtag, inside its quotes.
    fn text_before_tag_ends(text: &str) -> Result<Vec<String>> {
        let mut extractor = typst_extractor()?;
        Ok(extractor
            .extract(text, "typst", &ExtractOptions::default())?
            .iter()
            .filter_map(|r| r.language_span?.tag_end)
            .map(|end| text[..end].to_string())
            .collect())
    }

    #[test]
    fn a_text_call_ends_its_tag_inside_the_quotes() -> Result<()> {
        let ends = text_before_tag_ends("#text(lang: \"en\")[An English aside.]\n")?;
        assert_eq!(ends, vec!["#text(lang: \"en".to_string()]);
        Ok(())
    }

    #[test]
    fn a_set_rule_ends_its_tag_inside_the_quotes() -> Result<()> {
        let ends = text_before_tag_ends("#set text(lang: \"de\", size: 11pt)\n\nEin Satz.\n")?;
        assert_eq!(ends, vec!["#set text(lang: \"de".to_string()]);
        Ok(())
    }

    #[test]
    fn a_set_rule_applies_to_the_rest_of_its_block() -> Result<()> {
        let ranges = extract_with_languages(
            "#set text(lang: \"fr\")\n\nDu texte en francais.\n\n             #[\n  #set text(lang: \"en\")\n  An English aside.\n]\n\nEncore du francais.\n",
        )?;
        let tagged: Vec<_> = ranges.iter().map(|(_, lang)| lang.as_deref()).collect();
        // The set rule inside the block does not leak back out of it.
        assert_eq!(tagged, vec![Some("fr"), Some("en"), Some("fr")]);
        Ok(())
    }

    #[test]
    fn a_region_argument_becomes_the_bcp_47_subtag() -> Result<()> {
        let ranges =
            extract_with_languages("#set text(lang: \"de\", region: \"CH\")\n\nEin Satz.\n")?;
        assert_eq!(ranges[0].1.as_deref(), Some("de-CH"));
        Ok(())
    }

    #[test]
    fn lang_on_another_function_is_not_a_language_declaration() -> Result<()> {
        // `lang` means something else outside `text`, so only `text` is read.
        let ranges = extract_with_languages("#figure(lang: \"en\")[A caption.]\n")?;
        assert_eq!(ranges[0].1, None);
        Ok(())
    }

    #[test]
    fn two_languages_on_one_line_are_not_bridged_into_one_range() -> Result<()> {
        let ranges = extract_with_languages("Du francais #text(lang: \"en\")[and English] ici.\n")?;
        let tagged: Vec<_> = ranges.iter().map(|(_, lang)| lang.as_deref()).collect();
        assert_eq!(tagged, vec![None, Some("en"), None]);
        Ok(())
    }

    fn checked(text: &str) -> Vec<String> {
        crate::prose::shared::checked("typst", text)
    }

    #[test]
    fn a_sentence_goes_on_after_what_is_skipped_in_it() {
        for skipped in [
            "@key",
            "@key[p. 7]",
            "#cite(<key>, form: \"prose\")",
            "$x$",
            "`code`",
            "/* a comment */",
            "// a comment\n",
            "\n// a comment\n",
            "<label>",
            "https://example.com",
            "#h(1em)",
            "#link(\"https://example.com\")",
            "@one @two",
        ] {
            for rest in ["Karl", ", and", "12 people", "after"] {
                let text = format!("Said before {skipped} {rest} said.");
                assert_eq!(
                    checked(&text),
                    [format!("Said before {rest} said.")],
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn a_comment_on_its_own_line_leaves_no_empty_line() {
        let text = "Said before\n// a comment\nKarl said.";
        let ranges = typst_extractor()
            .and_then(|mut e| e.extract(text, "typst", &ExtractOptions::default()))
            .expect("it extracts");
        assert!(!ranges[0].extract_text(text).contains('\n'));
    }

    #[test]
    fn the_content_of_an_inline_call_is_part_of_the_sentence() {
        for call in [
            "#highlight[Karl]",
            "#text(fill: red)[Karl]",
            "#link(\"https://example.com\")[Karl]",
            "#strong[#emph[Karl]]",
        ] {
            let text = format!("Said by {call} There.");
            assert_eq!(checked(&text), ["Said by Karl There."], "{text}");
        }
    }

    #[test]
    fn a_footnote_is_checked_apart_from_its_sentence() {
        let text = "Said before#footnote[A short _note_.] Karl said.\n\nNext one.";
        assert_eq!(
            checked(text),
            ["Said before Karl said.", "A short note .", "Next one."]
        );
        // The sentence goes on after a call that is not Typst's own, which must join
        // it to the sentence and not to the footnote.
        let text = "Said before#footnote[A note] Karl #todo() says so.";
        assert_eq!(checked(text), ["Said before Karl says so.", "A note"]);
        // A footnote before any text, and one with a citation in it.
        assert_eq!(
            checked("#footnote[See @key Karl.] Said."),
            ["See Karl.", "Said."]
        );
    }

    #[test]
    fn a_footnote_at_the_end_of_its_sentence_stays_apart() {
        assert_eq!(
            checked("We test it#footnote[see the appendix]\n\nNext."),
            ["We test it", "see the appendix", "Next."]
        );
    }

    #[test]
    fn blocks_still_separate_prose() {
        for block in [
            "$ x + y $",
            "#figure(caption: \"c\")[]",
            "#align(center)[]",
            "#raw(block: true, \"x\")",
            "```\ncode\n```",
            "@key\n\n",
            "\n\n@key",
        ] {
            let text = format!("Said before {block} Karl said.");
            assert_eq!(checked(&text), ["Said before", "Karl said."], "{text}");
        }
    }

    #[test]
    fn a_heading_is_apart_from_the_text_under_it() {
        assert_eq!(
            checked("= Title <lbl>\nKarl said.\n== Other\nMore."),
            ["Title", "Karl said.", "Other", "More."]
        );
    }

    #[test]
    fn content_in_a_named_argument_is_kept() {
        assert_eq!(checked("#link(\"u\", body: [Karl])"), ["Karl"]);
        assert_eq!(checked("#cite(<k>, supplement: [Karl])"), ["Karl"]);
    }

    #[test]
    fn a_bracket_that_is_not_closed_yet_is_read() {
        for text in [
            "Said #highlight[Größe é",
            "Said #footnote[é",
            "Said #strong[",
        ] {
            let _ = checked(text);
        }
    }

    #[test]
    fn a_sentence_goes_on_past_a_call_that_has_text_on_its_line() {
        for (text, read) in [
            ("We use #gls(\"OS\"), hardware.", "We use , hardware."),
            ("We use #gls(\"x\") Karl said.", "We use Karl said."),
            ("We provide #gls(\"CI\")\nand more.", "We provide and more."),
            ("We provide\n#gls(\"CI\") and more.", "We provide and more."),
            ("We use #gls(\"a\") #gls(\"b\") Daily.", "We use Daily."),
            ("Printed #date.display() By us.", "Printed By us."),
            ("Printed #meta.title By us.", "Printed By us."),
            ("We use #gls(\n  \"x\",\n) Daily.", "We use Daily."),
            (
                "We use #mybold[very] Good tools.",
                "We use very Good tools.",
            ),
        ] {
            assert_eq!(checked(text), [read], "{text}");
        }
    }

    #[test]
    fn a_call_in_a_list_item_or_a_heading_is_judged_the_same_way() {
        assert_eq!(
            checked("- #gls(\"x\") Karl said.\n- Then #todo() Anna."),
            ["Karl said.", "Then Anna."]
        );
        assert_eq!(checked("== The #gls(\"OS\") Kernel"), ["The Kernel"]);
    }

    #[test]
    fn a_call_alone_on_its_lines_separates_the_prose_around_it() {
        for text in [
            "Said before\n#todo()\nKarl said.",
            "Said before\n#gls(\"a\") #gls(\"b\")\nKarl said.",
            "Said before\n#info(\n  1,\n)\nKarl said.",
            "Said before\n\n#gls(\"a\") Karl said.",
        ] {
            let read = checked(text);
            assert_eq!(
                read.first().map(String::as_str),
                Some("Said before"),
                "{text}"
            );
        }
        assert_eq!(
            checked("Said before\n#info[Boxed text]\nKarl said."),
            ["Said before", "Boxed text", "Karl said."]
        );
    }

    #[test]
    fn content_that_is_a_sentence_of_its_own_is_checked_apart() {
        assert_eq!(
            checked("We test #todo[Fix this later.] Every day."),
            ["We test Every day.", "Fix this later."]
        );
        assert_eq!(
            checked("We test it. #todo[Fix this later.]"),
            ["We test it.", "Fix this later."]
        );
    }

    #[test]
    fn typst_functions_that_place_blocks_still_separate() {
        for block in [
            "#figure[]",
            "#table(columns: 2)",
            "#grid.cell[]",
            "#image(\"a.png\")",
            "#v(1em)",
            "#pagebreak()",
            "#std.align(center)[]",
        ] {
            let text = format!("Said before {block} Karl said.");
            assert_eq!(checked(&text), ["Said before", "Karl said."], "{text}");
        }
    }

    #[test]
    fn content_that_is_not_a_sentence_is_part_of_the_one_around_it() {
        for (call, read) in [
            ("#sidenote[see chapter 2]", "see chapter 2"),
            ("#eg[e.g.]", "e.g."),
            ("#mybold[Very]", "Very"),
            ("#mybold[Berlin.]", "Berlin."),
        ] {
            let text = format!("We go {call} there.");
            assert_eq!(checked(&text), [format!("We go {read} there.")], "{text}");
        }
    }

    #[test]
    fn a_call_in_the_content_of_a_call_is_judged_by_that_content() {
        assert_eq!(checked("We #mybold[#gls(\"x\")] Do it."), ["We Do it."]);
        assert_eq!(
            checked("#info[We use #gls(\"x\") Daily.]"),
            ["We use Daily."]
        );
        // Two calls alone on a line do not make text for each other.
        assert_eq!(
            checked("Said before\n#tag[One] #tag[Two]\nKarl said."),
            ["Said before", "One", "Two", "Karl said."]
        );
    }

    fn checked_with(text: &str, inline: &[&str], aside: &[&str]) -> Vec<String> {
        let config = crate::config::TypstConfig {
            inline_functions: inline.iter().map(ToString::to_string).collect(),
            aside_functions: aside.iter().map(ToString::to_string).collect(),
        };
        let latex = crate::config::LaTeXConfig::default();
        typst_extractor()
            .and_then(|mut e| e.extract(text, "typst", &ExtractOptions::new(&latex, &config)))
            .expect("it extracts")
            .iter()
            .map(|r| {
                r.extract_text(text)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    #[test]
    fn a_listed_inline_function_is_in_the_sentence_wherever_it_stands() {
        let text = "Said before\n#gls(\"x\")\nKarl said.";
        assert_eq!(
            checked_with(text, &["gls"], &[]),
            ["Said before Karl said."]
        );
        let text = "We use\n#theme.term[Fine tools.]\ndaily.";
        assert_eq!(
            checked_with(text, &["theme.term"], &[]),
            ["We use Fine tools. daily."]
        );
        // One of Typst's own.
        assert_eq!(
            checked_with("Said before #figure() Karl said.", &["figure"], &[]),
            ["Said before Karl said."]
        );
    }

    #[test]
    fn a_listed_aside_function_is_checked_apart() {
        assert_eq!(
            checked_with("We go #sidenote[see chapter 2] there.", &[], &["sidenote"]),
            ["We go there.", "see chapter 2"]
        );
        assert_eq!(
            checked_with("We go there #sidenote[see chapter 2]", &[], &["sidenote"]),
            ["We go there", "see chapter 2"]
        );
        // Both lists: the aside wins.
        assert_eq!(
            checked_with("We go #x[there] now.", &["x"], &["x"]),
            ["We go now.", "there"]
        );
        // One of Typst's own.
        assert_eq!(
            checked_with("We go #emph[there] now.", &[], &["emph"]),
            ["We go now.", "there"]
        );
    }

    /// The one range of `text`, as an engine is given it, its signs as they are shown.
    fn passage_of(text: &str) -> crate::prose::Passage {
        let mut ranges = typst_extractor()
            .and_then(|mut e| e.extract(text, "typst", &ExtractOptions::default()))
            .expect("it extracts");
        assert_eq!(ranges.len(), 1, "{text}: {ranges:?}");
        ranges.remove(0).passage(text)
    }

    #[test]
    fn a_shorthand_does_not_end_the_sentence() {
        for (text, read, shown) in [
            (
                "Testsatz (\u{a7}~42) *b*.",
                "Testsatz (\u{a7} 42)  b .",
                "\u{a0}",
            ),
            (
                "Herr~M\u{fc}ller und Herr~m\u{fc}ller.",
                "Herr M\u{fc}ller und Herr m\u{fc}ller.",
                "\u{a0}\u{a0}",
            ),
            ("Siehe (S. 5--6) *b*.", "Siehe (S. 5--6)  b .", "\u{2013}"),
            (
                "Von (Bonn---Wien) *b*.",
                "Von (Bonn---Wien)  b .",
                "\u{2014}",
            ),
            (
                "Er kam (... Dann nicht) *b*.",
                "Er kam (... Dann nicht)  b .",
                "",
            ),
            (
                "Er ging *fort*... Dann nicht...",
                "Er ging  fort ... Dann nicht...",
                "",
            ),
        ] {
            let passage = passage_of(text);
            assert_eq!(passage.text, read);
            let signs: String = passage.signs.iter().map(|sign| sign.shown).collect();
            assert_eq!(signs, shown, "{text}");
            for sign in &passage.signs {
                assert!(text.is_char_boundary(sign.start) && text.is_char_boundary(sign.end));
            }
        }
    }

    #[test]
    fn a_place_to_break_a_word_leaves_it_whole() {
        let passage = passage_of("Eine Donau-?dampfschiff.");
        assert_eq!(passage.skipped, [(10, 12)]);
    }

    #[test]
    fn a_shorthand_beside_a_formula_is_no_word() -> Result<()> {
        // `$x$~is`: what is said of `is` is about the formula that was skipped.
        let text = "Here $x$~is it.";
        let range = &typst_extractor()?.extract(text, "typst", &ExtractOptions::default())?[0];
        assert!(range.suppresses_diagnostic(text, 9, 11, "grammar.agreement"));
        assert!(!range.suppresses_diagnostic(text, 9, 11, "spelling.typo"));
        Ok(())
    }

    #[test]
    fn a_word_touching_a_shorthand_is_whole() -> Result<()> {
        for text in [
            "He came---slwly---to it.",
            "He slwly... then left.",
            "Pages 5--slwly.",
        ] {
            let range = &typst_extractor()?.extract(text, "typst", &ExtractOptions::default())?[0];
            let at = u32::try_from(text.find("slwly").unwrap())?;
            assert!(
                !range.suppresses_diagnostic(text, at, at + 5, "spelling.typo"),
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_escape_is_read_without_its_backslash() {
        for (text, skipped) in [
            ("It is AT\\&T here.", vec![(8, 9)]),
            ("Use snake\\_case.", vec![(9, 10)]),
            ("He paid 5\\$ then.", vec![(9, 10)]),
        ] {
            assert_eq!(passage_of(text).skipped, skipped, "{text}");
        }
        let passage = passage_of("Ein Caf\\u{e9} *b*.");
        assert_eq!(passage.signs.len(), 1);
        assert_eq!(passage.signs[0].shown, '\u{e9}');
        assert_eq!((passage.signs[0].start, passage.signs[0].end), (7, 13));
    }
}
