//! Where the result of a `#…` call stands: in the sentence it is called in, beside it,
//! or apart.
//!
//! Typst's own functions are known by name. Any other is judged by where its call
//! stands: with text on its line it is part of the sentence, alone on its lines it is
//! not. `typst.inline_functions` and `typst.aside_functions` in the config say what the
//! position does not show.

use std::ops::Range;

use tree_sitter::Node;

use super::shared::child_of_kind;

/// What the config says about functions that are not Typst's own.
#[derive(Default, Clone, Copy)]
pub struct TypstExtras<'a> {
    /// Functions whose result stands in the sentence.
    pub inline_functions: &'a [String],
    /// Functions whose content stands beside the sentence, as a footnote's does.
    pub aside_functions: &'a [String],
}

/// Functions of Typst's own whose result stands in the sentence they are called in.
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

/// Functions of Typst's own that place a block, or arrange what they are given.
///
/// Text around one is a sentence of its own, unless it goes on in lower case (see
/// [`super::shared::merge_continuations`]). Also covers what hangs off them, such as
/// `table.cell`.
const BLOCK_CALLS: &[&str] = &[
    "align",
    "bibliography",
    "block",
    "circle",
    "colbreak",
    "columns",
    "curve",
    "divider",
    "document",
    "ellipse",
    "enum",
    "figure",
    "grid",
    "heading",
    "hide",
    "image",
    "layout",
    "line",
    "list",
    "math",
    "move",
    "outline",
    "pad",
    "page",
    "pagebreak",
    "par",
    "parbreak",
    "place",
    "polygon",
    "quote",
    "rect",
    "repeat",
    "rotate",
    "scale",
    "skew",
    "square",
    "stack",
    "table",
    "terms",
    "title",
    "v",
];

/// Where the result of a `code` node stands.
pub(super) enum Placement {
    /// In the sentence, without text of its own.
    Inline,
    /// In the sentence, and so is the content between these offsets.
    Around(Range<usize>),
    /// A mark in the sentence, for content that stands elsewhere.
    Aside,
    /// Not in the sentence, or not known to be: a figure, a call on a line of its own.
    Apart,
}

/// Whether `node` is math set in the line: display math has a space inside both `$`.
pub(super) fn is_inline_math(node: Node, text: &str) -> bool {
    node.kind() == "math"
        && text[node.byte_range()]
            .strip_prefix('$')
            .is_some_and(|inner| !inner.starts_with(char::is_whitespace))
}

/// What a `code` node calls or reads: `gls`, `date.display`, `name`.
struct Callee<'t, 'n> {
    /// The `call`, `field` or `ident` under the `code` node.
    node: Node<'n>,
    /// The function as the source writes it, without its arguments.
    name: &'t str,
}

impl<'t, 'n> Callee<'t, 'n> {
    /// `None` for code that names nothing: `#if`, `#{ … }`, `#set`.
    fn of(code: Node<'n>, text: &'t str) -> Option<Self> {
        let mut cursor = code.walk();
        let node = code
            .children(&mut cursor)
            .find(|child| matches!(child.kind(), "call" | "field" | "ident"))?;
        let mut head = node;
        while head.kind() == "call" {
            head = head.child(0)?;
        }
        let name = &text[head.byte_range()];
        Some(Self {
            node,
            name: name.strip_prefix("std.").unwrap_or(name),
        })
    }

    fn is_listed(&self, names: &[String]) -> bool {
        names.iter().any(|name| name == self.name)
    }

    /// Whether this is a block function of Typst's, or one that hangs off one.
    fn places_a_block(&self) -> bool {
        let root = self.name.split('.').next().unwrap_or(self.name);
        BLOCK_CALLS.contains(&root)
    }

    /// Whether a flow function is given arguments that keep it in the line:
    /// not `#raw(block: true, …)`, and not `#strong([…])`.
    fn arguments_keep_it_in_line(&self, text: &str) -> bool {
        // `#link("…")[…]` is a call of the call `link("…")` with the content.
        let head = child_of_kind(self.node, "call").unwrap_or(self.node);
        child_of_kind(head, "group").is_none_or(|arguments| {
            let arguments = &text[arguments.byte_range()];
            !arguments.contains("block") && !arguments.contains('[')
        })
    }

    /// Where the call stands, given that it is in the sentence.
    fn joined(&self) -> Placement {
        let mut contents = Vec::new();
        contents_of(self.node, &mut contents);
        match contents[..] {
            [] => Placement::Inline,
            [content] => {
                // Read off the brackets: the closing one is missing while it is typed.
                match (child_of_kind(content, "["), child_of_kind(content, "]")) {
                    (Some(open), Some(close)) if open.end_byte() <= close.start_byte() => {
                        Placement::Around(open.end_byte()..close.start_byte())
                    }
                    _ => Placement::Apart,
                }
            }
            _ => Placement::Apart,
        }
    }
}

/// The content blocks of a call: its body and those among its arguments.
fn contents_of<'n>(node: Node<'n>, out: &mut Vec<Node<'n>>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "content" => out.push(child),
            "raw_blck" | "raw_span" | "math" | "comment" => {}
            _ => contents_of(child, out),
        }
    }
}

/// A run of text a reader sees, and the content block it is in.
struct Seen {
    at: Range<usize>,
    /// Where the innermost content block of a call that is not a flow function starts;
    /// 0 outside every one.
    scope: usize,
}

/// One document, as far as judging its calls needs it.
pub(super) struct Calls<'t> {
    pub text: &'t str,
    extras: TypstExtras<'t>,
    /// In document order.
    seen: Vec<Seen>,
    /// The offset of every line break.
    breaks: Vec<usize>,
}

impl<'t> Calls<'t> {
    pub fn new(text: &'t str, root: Node, extras: TypstExtras<'t>) -> Self {
        let mut calls = Self {
            text,
            extras,
            seen: Vec::new(),
            breaks: text.match_indices('\n').map(|(at, _)| at).collect(),
        };
        calls.see(root, 0, false);
        calls
    }

    /// Note the visible text under `node`. `apart` says that a content block below
    /// here holds text of its own, not text of the lines around it.
    fn see(&mut self, node: Node, mut scope: usize, mut apart: bool) {
        match node.kind() {
            "comment" | "raw_blck" | "label" => return,
            "math" if !is_inline_math(node, self.text) => return,
            "math" | "raw_span" | "url" | "ref" | "escape" => {
                self.seen.push(Seen {
                    at: node.byte_range(),
                    scope,
                });
                return;
            }
            "text" => {
                // A comment after a word is inside the word's text node.
                let mut from = node.start_byte();
                let mut cursor = node.walk();
                for comment in node.children(&mut cursor) {
                    if comment.kind() == "comment" {
                        self.see_text(from..comment.start_byte(), scope);
                        from = comment.end_byte();
                    }
                }
                self.see_text(from..node.end_byte(), scope);
                return;
            }
            "code" => {
                apart = Callee::of(node, self.text).is_none_or(|callee| {
                    !FLOW_CALLS.contains(&callee.name)
                        && !callee.is_listed(self.extras.inline_functions)
                });
            }
            "content" if apart => {
                scope = node.start_byte();
                apart = false;
            }
            _ => {}
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.see(child, scope, apart);
        }
    }

    fn see_text(&mut self, at: Range<usize>, scope: usize) {
        if !self.text[at.clone()].trim().is_empty() {
            self.seen.push(Seen { at, scope });
        }
    }

    /// The visible text that overlaps `range`.
    fn seen_in(&self, range: Range<usize>) -> impl Iterator<Item = &Seen> {
        let first = self.seen.partition_point(|s| s.at.end <= range.start);
        self.seen[first..]
            .iter()
            .take_while(move |s| s.at.start < range.end)
    }

    /// Whether the lines `call` starts and ends on have text of `scopes` outside it.
    fn is_on_a_line_of_text(&self, call: Range<usize>, scopes: &[usize]) -> bool {
        let before = self.breaks.partition_point(|&at| at < call.start);
        let start = before.checked_sub(1).map_or(0, |i| self.breaks[i] + 1);
        let after = self.breaks.partition_point(|&at| at < call.end);
        let end = self.breaks.get(after).copied().unwrap_or(self.text.len());
        self.seen_in(start..call.start)
            .chain(self.seen_in(call.end..end))
            .any(|s| scopes.contains(&s.scope))
    }

    /// Whether `content` reads as a sentence by itself: it does not start in lower
    /// case, and ends as a sentence does.
    fn is_a_sentence(&self, content: Range<usize>) -> bool {
        let through = self.seen.partition_point(|s| s.at.start < content.end);
        let Some(last) = self.seen[..through]
            .last()
            .filter(|s| s.at.start >= content.start)
        else {
            return false;
        };
        let last = self.text[last.at.clone()].trim();
        let initial = self
            .seen_in(content.clone())
            .find_map(|s| self.text[s.at.clone()].chars().find(|c| c.is_alphabetic()));
        let starts = initial.is_some_and(|c| !c.is_lowercase());
        // A single word with a full stop is an abbreviation; CJK needs no space.
        let several_words = self.text[content].trim().contains(char::is_whitespace);
        starts
            && (last.ends_with(['。', '！', '？'])
                || several_words && last.ends_with(['.', '!', '?']))
    }

    /// Where the result of the `code` node stands. `scopes` are those of the content
    /// blocks its sentence runs through.
    pub fn placement(&self, code: Node, scopes: &[usize]) -> Placement {
        let Some(callee) = Callee::of(code, self.text) else {
            return Placement::Apart;
        };
        if callee.is_listed(self.extras.aside_functions) {
            return Placement::Aside;
        }
        if callee.is_listed(self.extras.inline_functions) {
            return callee.joined();
        }
        if ASIDE_CALLS.contains(&callee.name) {
            return Placement::Aside;
        }
        if FLOW_CALLS.contains(&callee.name) {
            return if callee.arguments_keep_it_in_line(self.text) {
                callee.joined()
            } else {
                Placement::Apart
            };
        }
        if callee.places_a_block() || !self.is_on_a_line_of_text(code.byte_range(), scopes) {
            return Placement::Apart;
        }
        match callee.joined() {
            Placement::Around(content) if self.is_a_sentence(content.clone()) => Placement::Aside,
            placement => placement,
        }
    }
}
