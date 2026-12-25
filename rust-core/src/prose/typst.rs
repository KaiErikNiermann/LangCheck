use std::ops::Range;

use tree_sitter::Node;

use super::shared::{
    absorb_linebreak_left, absorb_linebreak_right, child_of_kind, dedup_exclusions,
};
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
/// [`is_inline_math`]. For calls, see [`FLOW_CALLS`].
const INLINE_NODES: &[&str] = &[
    "raw_span",
    "comment",
    "label",
    "ref",
    "url",
    "escape",
    "linebreak",
];

/// Functions of Typst's own whose result stands in the sentence they are called in.
///
/// Any other function may place a block, so text after it is joined only when it
/// goes on in lower case (see [`super::shared::merge_continuations`]).
const FLOW_CALLS: &[&str] = &[
    "box",
    "emph",
    "h",
    "highlight",
    "linebreak",
    "link",
    "lower",
    "overline",
    "raw",
    "ref",
    "smallcaps",
    "strike",
    "strong",
    "sub",
    "super",
    "text",
    "underline",
    "upper",
];

/// Functions whose place in the sentence is a mark, and whose content is not part of it.
const ASIDE_CALLS: &[&str] = &["cite", "footnote"];

/// Extract prose ranges from a Typst AST.
///
/// Collects text from paragraphs, headings, and list items while
/// skipping code blocks, math, set/show rules, imports, and other
/// non-prose elements. Inline markup (emphasis, strong) is bridged, and so is
/// what stands inside a sentence: a reference, a comment, inline math.
///
/// The text of a footnote is a range of its own, inside the range of the
/// sentence that carries it, which has it as an exclusion.
pub fn extract(text: &str, root: Node) -> Vec<ProseRange> {
    let mut walk = Walk::new(text);
    walk.collect_prose(root, None);
    let mut ranges = walk.ranges;
    dedup_exclusions(&mut ranges);
    ranges
}

/// The walk over one document, or over one footnote in it.
struct Walk<'t> {
    text: &'t str,
    ranges: Vec<ProseRange>,
    /// What was skipped inside the sentence since the last text, in order.
    skipped: Vec<(usize, usize)>,
    /// The next text belongs to another block, whatever is before it.
    at_block_start: bool,
}

impl<'t> Walk<'t> {
    const fn new(text: &'t str) -> Self {
        Self {
            text,
            ranges: Vec::new(),
            skipped: Vec::new(),
            at_block_start: false,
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
            if INLINE_NODES.contains(&kind) || is_inline_math(node, self.text) {
                self.skipped.push((node.start_byte(), node.end_byte()));
            } else if !OPAQUE_NODES.contains(&kind) {
                self.collect_code(node, lang);
            }
            return;
        }

        // Text leaf nodes are the primary prose content
        if kind == "text" {
            // A comment after a word is inside the word's text node.
            let mut at = node.start_byte();
            let mut cursor = node.walk();
            for comment in node.children(&mut cursor) {
                if comment.kind() == "comment" {
                    self.add_text(at, comment.start_byte(), lang);
                    self.skipped
                        .push((comment.start_byte(), comment.end_byte()));
                    at = comment.end_byte();
                }
            }
            self.add_text(at, node.end_byte(), lang);
            return;
        }

        // Heading text: extract the text content, skip the # markers
        if kind == "heading" {
            self.at_block_start = true;
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if matches!(child.kind(), "text" | "emph" | "strong") {
                    self.collect_prose(child, lang);
                }
            }
            self.at_block_start = true;
            return;
        }

        // Recurse into children for container nodes. A `#set text(lang: …)` applies
        // to its later siblings, so the walk carries it forward from where it sits.
        let mut declared: Option<Declared> = None;
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if let Some(found) = set_rule_language(child, self.text) {
                declared = Some(found);
            }
            self.collect_prose(child, declared.as_ref().or(lang));
        }
    }

    /// Add the text `start..end` without the space around it, to the last range
    /// where the sentence goes on.
    fn add_text(&mut self, start: usize, end: usize, lang: Option<&Declared>) {
        let node_text = &self.text[start..end];
        let end = start + node_text.trim_end().len();
        let start = start + node_text.len() - node_text.trim_start().len();
        if start >= end {
            return;
        }
        let skipped = std::mem::take(&mut self.skipped);
        let at_block_start = std::mem::take(&mut self.at_block_start);
        // Only bridge into a range written in the same language, or the
        // two halves would be checked as one under whichever came first.
        if let Some(last) = self.ranges.last_mut()
            && !at_block_start
            && last.language.as_deref() == lang.map(|d| d.tag.as_str())
            && is_bridgeable(self.text, last.end_byte, start, &skipped)
        {
            exclude_gap(
                self.text,
                last.end_byte,
                start,
                &skipped,
                &mut last.exclusions,
            );
            last.end_byte = end;
            return;
        }
        self.ranges.push(ProseRange {
            start_byte: start,
            end_byte: end,
            exclusions: Vec::new(),
            language: lang.map(|d| d.tag.clone()),
            language_span: lang.map(|d| d.span),
        });
    }

    /// Collect the prose in a `code` node, noting where its call stands in a sentence.
    fn collect_code(&mut self, node: Node, lang: Option<&Declared>) {
        let (start, end) = (node.start_byte(), node.end_byte());
        match placement(node, self.text) {
            Placement::Aside => {
                let mut aside = Walk::new(self.text);
                aside.collect_nested_content(node, lang);
                // Before the sentence's own next text, so not to `ranges` while
                // the sentence is open: the last range is the one text joins.
                let at = self.ranges.len().saturating_sub(1);
                self.ranges.splice(at..at, aside.ranges);
                self.skipped.push((start, end));
            }
            // `#highlight[` and `]` around the content, which is part of the sentence.
            Placement::Around(content) => {
                self.skipped.push((start, content.start));
                self.collect_nested_content(node, lang);
                self.skipped.push((content.end, end));
            }
            Placement::Inline => self.skipped.push((start, end)),
            Placement::Unknown => self.collect_nested_content(node, lang),
        }
    }

    /// Collect prose from content blocks nested inside a skipped code subtree.
    ///
    /// A call such as `#figure(caption: [A caption.])[Body text.]` parses as
    /// `code -> call -> (ident, group, content)`, so the prose only becomes
    /// reachable by descending past the skipped `code` node. Everything that is
    /// not a content block — idents, numbers, strings, argument names — stays
    /// skipped, and [`OPAQUE_NODES`] subtrees are not descended into at all.
    fn collect_nested_content(&mut self, node: Node, lang: Option<&Declared>) {
        // `#text(lang: "en")[…]` parses as a `call` whose head is the `text` call
        // and whose body is the sibling `content`, so the language is read off the
        // node whose children are being walked.
        let declared = call_language(node, self.text);
        let scope = declared.as_ref().or(lang);
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            let kind = child.kind();
            if kind == "content" {
                self.collect_prose(child, scope);
            } else if !OPAQUE_NODES.contains(&kind) {
                self.collect_nested_content(child, scope);
            }
        }
    }
}

/// Whether `node` is math set in the line: display math has a space inside both `$`.
fn is_inline_math(node: Node, text: &str) -> bool {
    node.kind() == "math"
        && text[node.byte_range()]
            .strip_prefix('$')
            .is_some_and(|inner| !inner.starts_with(char::is_whitespace))
}

/// Where the result of a `code` node stands.
enum Placement {
    /// In the sentence, without text of its own.
    Inline,
    /// In the sentence, and so is the content between these offsets.
    Around(Range<usize>),
    /// A mark in the sentence, for content that stands elsewhere.
    Aside,
    /// Not known: a user's function, a figure, a variable.
    Unknown,
}

/// Where the call in the `code` node stands, by the name of its function.
fn placement(code: Node, text: &str) -> Placement {
    let Some(call) = child_of_kind(code, "call") else {
        return Placement::Unknown;
    };
    // `#link("…")[…]` is a call of the call `link("…")` with the content.
    let content = child_of_kind(call, "content");
    let head = child_of_kind(call, "call").unwrap_or(call);
    let Some(name) = child_of_kind(head, "ident").map(|ident| &text[ident.byte_range()]) else {
        return Placement::Unknown;
    };
    if ASIDE_CALLS.contains(&name) {
        return Placement::Aside;
    }
    // `#raw(block: true, …)`, and `#strong([…])`, whose content is an argument.
    let in_line = child_of_kind(head, "group").is_none_or(|arguments| {
        let arguments = &text[arguments.byte_range()];
        !arguments.contains("block") && !arguments.contains('[')
    });
    if !FLOW_CALLS.contains(&name) || !in_line {
        return Placement::Unknown;
    }
    let Some(content) = content else {
        return Placement::Inline;
    };
    // Read off the brackets: the closing one is missing while it is being typed.
    if let (Some(open), Some(close)) = (child_of_kind(content, "["), child_of_kind(content, "]"))
        && open.end_byte() <= close.start_byte()
    {
        return Placement::Around(open.end_byte()..close.start_byte());
    }
    Placement::Unknown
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

/// Characters that delimit inline markup and are not part of the prose.
///
/// Left in the checked text, `_réception_` reaches `LanguageTool` as one token
/// and comes back as a French misspelling. Excluded, the emphasis is invisible
/// to the engine and the sentence still reads as one sentence.
///
/// Quotes and apostrophes are deliberately absent. Typst parses `n'est` as two
/// text nodes around a smart quote, so the apostrophe arrives here as a gap —
/// and excluding it would hand the engine `n est`, breaking every French
/// contraction in the document.
const MARKUP_DELIMITERS: &[char] = &['*', '_', '`'];

/// Record the markup delimiters inside a bridged gap as exclusions.
///
/// Per run rather than the whole gap, so the whitespace and quotes between the
/// delimiters survive as the word boundaries they are.
fn exclude_markup(text: &str, from: usize, to: usize, out: &mut Vec<(usize, usize)>) {
    let mut run: Option<usize> = None;
    for (offset, ch) in text[from..to].char_indices() {
        let at = from + offset;
        if MARKUP_DELIMITERS.contains(&ch) {
            run.get_or_insert(at);
        } else if let Some(start) = run.take() {
            out.push((start, at));
        }
    }
    if let Some(start) = run {
        out.push((start, to));
    }
}

/// Record what is between two texts of one sentence as exclusions: the `skipped`
/// spans, and the markup delimiters between those.
///
/// A line break next to a skipped span goes with it, or a comment on a line of
/// its own would leave the engines an empty line in the middle of the sentence.
fn exclude_gap(
    text: &str,
    from: usize,
    to: usize,
    skipped: &[(usize, usize)],
    out: &mut Vec<(usize, usize)>,
) {
    let mut at = from;
    for &(start, end) in skipped {
        exclude_markup(text, at, start, out);
        out.push((
            absorb_linebreak_left(text.as_bytes(), from, start),
            absorb_linebreak_right(text.as_bytes(), to, end),
        ));
        at = end;
    }
    exclude_markup(text, at, to, out);
}

/// Check if a gap between text nodes can be bridged.
///
/// Outside the `skipped` spans, a gap of whitespace (no empty line) and inline
/// markup delimiters (`*`, `_`, `` ` ``) is bridgeable.
fn is_bridgeable(text: &str, from: usize, to: usize, skipped: &[(usize, usize)]) -> bool {
    let plain = |gap: &str| {
        !gap.contains("\n\n")
            && !gap.contains("\r\n\r\n")
            && gap
                .chars()
                .all(|c| c.is_whitespace() || "*/_ \"'`".contains(c))
    };
    let mut at = from;
    for &(start, end) in skipped {
        if !text.get(at..start).is_some_and(plain) {
            return false;
        }
        at = end;
    }
    text.get(at..to).is_some_and(plain)
}

#[cfg(test)]
mod tests {
    use crate::prose::ProseExtractor;
    use crate::prose::latex::LatexExtras;
    use anyhow::Result;

    fn typst_extractor() -> Result<ProseExtractor> {
        let language: tree_sitter::Language = crate::grammars::TYPST.into();
        ProseExtractor::new(language)
    }

    fn extract_all_prose(text: &str) -> Result<String> {
        let mut extractor = typst_extractor()?;
        let ranges = extractor.extract(text, "typst", &LatexExtras::default())?;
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
        let ranges = extractor.extract(text, "typst", &LatexExtras::default())?;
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
        let ranges = extractor.extract("", "typst", &LatexExtras::default())?;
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
            .extract(text, "typst", &LatexExtras::default())?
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
            .extract(text, "typst", &LatexExtras::default())?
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

    /// The text of each range, as the engines read it, with blanks collapsed.
    fn checked(text: &str) -> Vec<String> {
        let ranges = typst_extractor()
            .and_then(|mut e| e.extract(text, "typst", &LatexExtras::default()))
            .expect("it extracts");
        ranges
            .iter()
            .map(|r| {
                let read = r.extract_text(text);
                read.split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .collect()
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
            .and_then(|mut e| e.extract(text, "typst", &LatexExtras::default()))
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
        // The sentence goes on in lower case after a call that is not known, which
        // must join it to the sentence and not to the footnote.
        let text = "Said before#footnote[A note] Karl #todo() says so.";
        assert_eq!(checked(text), ["Said before Karl says so.", "A note"]);
        // A footnote before any text, and one with a citation in it.
        assert_eq!(
            checked("#footnote[See @key Karl.] Said."),
            ["See Karl.", "Said."]
        );
    }

    #[test]
    fn blocks_still_separate_prose() {
        for block in [
            "$ x + y $",
            "#figure(caption: \"c\")[]",
            "#align(center)[]",
            "#todo()",
            "#name",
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
}
