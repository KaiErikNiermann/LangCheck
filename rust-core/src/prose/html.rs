use tree_sitter::Node;

use super::ProseRange;
use super::sentence::{Delimiters, Sentences};
use super::shared::child_of_kind;

/// Elements that stand in a sentence, with content that is part of it.
///
/// Any other element is a block, an element of the page's own included. So is `br`:
/// what it separates are more often lines, as in an address, than halves of a sentence.
const INLINE_ELEMENTS: &[&str] = &[
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "cite", "data", "del", "dfn", "em", "font",
    "i", "img", "ins", "label", "mark", "nobr", "q", "s", "small", "span", "strike", "strong",
    "sub", "sup", "time", "tt", "u", "wbr",
];

/// Elements that stand in a sentence, with content that is not prose.
const OPAQUE_INLINE_ELEMENTS: &[&str] = &["code", "kbd", "math", "samp", "svg", "var"];

/// Blocks with content that is not prose.
const OPAQUE_BLOCKS: &[&str] = &["pre", "script", "style", "textarea"];

/// Extract prose ranges from an HTML syntax tree: a block's text is one range, across
/// the inline elements, comments and character references in it.
pub fn extract(text: &str, root: Node) -> Vec<ProseRange> {
    let mut sentences = Sentences::new(text, Delimiters::NONE);
    collect(root, text, &mut sentences);
    sentences.finish()
}

fn collect(node: Node, text: &str, out: &mut Sentences) {
    match node.kind() {
        "text" => out.text(node.start_byte(), node.end_byte(), None),
        "comment" | "entity" => out.skip(node.start_byte(), node.end_byte()),
        "element" | "script_element" | "style_element" => collect_element(node, text, out),
        // A stray end tag, a doctype, what could not be parsed.
        "erroneous_end_tag" | "doctype" => out.end_block(),
        _ => collect_children(node, text, out),
    }
}

fn collect_children(node: Node, text: &str, out: &mut Sentences) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect(child, text, out);
    }
}

fn collect_element(element: Node, text: &str, out: &mut Sentences) {
    let name = child_of_kind(element, "start_tag")
        .or_else(|| child_of_kind(element, "self_closing_tag"))
        .and_then(|tag| child_of_kind(tag, "tag_name"))
        .map_or_else(String::new, |name| {
            text[name.byte_range()].to_ascii_lowercase()
        });
    let name = name.as_str();

    if OPAQUE_INLINE_ELEMENTS.contains(&name) {
        out.skip(element.start_byte(), element.end_byte());
        return;
    }
    if OPAQUE_BLOCKS.contains(&name) {
        out.end_block();
        return;
    }
    if !INLINE_ELEMENTS.contains(&name) {
        out.end_block();
        collect_children(element, text, out);
        out.end_block();
        return;
    }
    let mut cursor = element.walk();
    for child in element.children(&mut cursor) {
        if matches!(child.kind(), "start_tag" | "end_tag" | "self_closing_tag") {
            out.skip(child.start_byte(), child.end_byte());
        } else {
            collect(child, text, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::prose::shared::checked;

    #[test]
    fn a_sentence_goes_on_across_inline_markup() {
        for (markup, read) in [
            ("<em>Hans</em>", "Hans "),
            ("<a href=\"x\"><b>Hans</b></a>", "Hans "),
            ("<code>recieve</code>", ""),
            ("<!-- a comment -->", ""),
            ("&amp;", ""),
            ("<img src=\"b.png\">", ""),
            ("<SPAN>Hans</SPAN>", "Hans "),
        ] {
            let html = format!("<p>Said before {markup} Karl said.</p>");
            assert_eq!(
                checked("html", &html),
                [format!("Said before {read}Karl said.")],
                "{html}"
            );
        }
    }

    #[test]
    fn blocks_separate_prose() {
        for html in [
            "<p>Said before</p><p>Karl said.</p>",
            "<li>Said before</li>\n<li>Karl said.</li>",
            "<td>Said before</td><td>Karl said.</td>",
            "Said before<br>Karl said.",
            "Said before<pre>code</pre>Karl said.",
            "Said before <script>let x;</script> Karl said.",
            "Said before <my-box>Karl said.</my-box>",
        ] {
            assert_eq!(
                checked("html", html),
                ["Said before", "Karl said."],
                "{html}"
            );
        }
    }

    #[test]
    fn a_character_reference_in_a_word_does_not_make_two_ranges() {
        assert_eq!(checked("html", "<p>We don&rsquo;t.</p>"), ["We don t."]);
    }
}
