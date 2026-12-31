//! Whether a word beside an HTML tag, a comment or a character reference is whole.
//!
//! Such markup is skipped inside a sentence, and says nothing of itself about the
//! word touching it: `<b>word</b>` holds a whole word, `w<b>or</b>d` pieces of one.
//! What decides is the text on the markup's other side.

use lang_check_str_match::match_str;

use crate::text_util::line_start;

/// Elements shown as something of their own: `s` in `<code>f()</code>s` is no word.
const SHOWN_AS_IS: &[&str] = &["code", "kbd", "math", "samp", "svg", "var"];

/// Named references to what cannot be part of a word.
///
/// Any other, `&eacute;` or one not known here, is taken for a letter.
const SEPARATORS: &[&str] = &[
    "nbsp", "ensp", "emsp", "thinsp", "quot", "ldquo", "rdquo", "bdquo", "laquo", "raquo",
    "lsaquo", "rsaquo", "ndash", "mdash", "hellip", "middot", "bull", "copy", "reg", "trade", "lt",
    "gt", "para", "sect", "dagger", "larr", "rarr", "times",
];

/// References to an apostrophe or a single quote, which may stand in a word (`don&rsquo;t`).
const QUOTES: &[&str] = &["apos", "lsquo", "rsquo", "sbquo"];

/// What a tag, comment or reference says about a word touching it.
enum Edge {
    /// The word ends, or begins, here.
    Separates,
    /// The word may go on past it.
    Transparent,
    /// It stands for a letter, or for something the word is fused to.
    Joins,
}

/// Whether the word ending at byte `pos` is whole, when markup starts there.
///
/// `None` when none does.
pub fn ends_word(text: &str, pos: usize) -> Option<bool> {
    let mut rest = text.get(pos..)?;
    let mut raised = false;
    let mut met = false;
    while let Some((markup, after)) = split_first(rest) {
        met = true;
        match edge_of(markup) {
            Edge::Separates => return Some(true),
            Edge::Joins => return Some(false),
            Edge::Transparent => {}
        }
        raised = tag_name(markup).is_some_and(|name| name.eq_ignore_ascii_case("sup"));
        rest = after;
    }
    met.then(|| {
        rest.chars().next().is_none_or(|next| {
            // `word<sup>1</sup>` is a note after the word, H<sub>2</sub>O is not.
            !continues_word(next) || (raised && next.is_numeric())
        })
    })
}

/// Whether the word starting at byte `pos` is whole, when markup ends there.
///
/// `None` when none does.
pub fn starts_word(text: &str, pos: usize) -> Option<bool> {
    let mut rest = text.get(..pos)?;
    let mut met = false;
    while let Some((before, markup)) = split_last(rest) {
        met = true;
        match edge_of(markup) {
            Edge::Separates => return Some(true),
            Edge::Joins => return Some(false),
            Edge::Transparent => {}
        }
        rest = before;
    }
    met.then(|| !rest.ends_with(continues_word))
}

/// Whether skipped markup is a space, or a break, where it is shown.
///
/// The text on both sides is one word if not: `un<b>believ</b>able`.
pub(super) fn parts_words(markup: &str) -> bool {
    markup.starts_with(char::is_whitespace)
        || (markup.ends_with(char::is_whitespace) && !ends_in_command(markup.trim_end()))
        // Between two content blocks of a Typst call.
        || markup == "]["
        || SPACES.iter().any(|space| markup.contains(space))
        || has_tie(markup)
        // By its name alone: looking for the end of every `<` takes quadratic time on a
        // text full of them.
        || markup
            .match_indices('<')
            .any(|(at, _)| tag_name(&markup[at..]).is_some_and(is_line_break))
        || markup.match_indices('&').any(|(at, _)| {
            let rest = &markup[at..];
            reference_len(rest).is_some_and(|len| matches!(edge_of(&rest[..len]), Edge::Separates))
        })
}

/// Whether LaTeX takes the space after `markup` as the end of a command: `Stra\ss e` is one
/// word.
fn ends_in_command(markup: &str) -> bool {
    let name = markup.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    name.len() < markup.len() && name.ends_with('\\')
}

/// Whether there is a `~` that is a space, as LaTeX and Typst have it: not Markdown's `~~`,
/// and not in an address, `/~name`.
fn has_tie(markup: &str) -> bool {
    markup
        .match_indices('~')
        .any(|(at, _)| !markup[..at].ends_with(['~', '/']) && !markup[at + 1..].starts_with('~'))
}

/// What LaTeX sets as a space or a new line. `\!` takes space away, and `\-` is a hyphen
/// that is mostly not there.
const SPACES: &[&str] = &[
    "\\\\",
    "\\ ",
    "\\,",
    "\\:",
    "\\;",
    "\\quad",
    "\\qquad",
    "\\newline",
];

fn continues_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}')
}

fn edge_of(markup: &str) -> Edge {
    if let Some(reference) = markup.strip_prefix('&') {
        return edge_of_reference(reference.trim_end_matches(';'));
    }
    match tag_name(markup) {
        Some(name) if is_line_break(name) => Edge::Separates,
        Some(name) if SHOWN_AS_IS.iter().any(|tag| name.eq_ignore_ascii_case(tag)) => Edge::Joins,
        _ => Edge::Transparent,
    }
}

const fn is_line_break(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("br")
}

fn edge_of_reference(name: &str) -> Edge {
    let code = match_str!(name {
        "#x{hex}" | "#X{hex}" => u32::from_str_radix(hex, 16).ok(),
        "#{decimal}" => decimal.parse().ok(),
        _ => {
            return if SEPARATORS.contains(&name) {
                Edge::Separates
            } else if QUOTES.contains(&name) {
                Edge::Transparent
            } else {
                Edge::Joins
            };
        }
    });
    match code.and_then(char::from_u32) {
        Some('\'' | '\u{2018}'..='\u{201A}') => Edge::Transparent,
        // The soft hyphen and the zero-width joiners stand inside words.
        Some('\u{AD}' | '\u{200B}'..='\u{200D}') | None => Edge::Joins,
        Some(c) if c.is_alphanumeric() => Edge::Joins,
        Some(_) => Edge::Separates,
    }
}

/// `strong` for `<strong class="x">` and `</strong>`; nothing for a comment.
fn tag_name(markup: &str) -> Option<&str> {
    let inside = markup.strip_prefix('<')?;
    let inside = inside.strip_prefix('/').unwrap_or(inside);
    let name = inside
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .next()?;
    (!name.is_empty()).then_some(name)
}

/// The tag, comment or reference `text` starts with, and what follows it.
fn split_first(text: &str) -> Option<(&str, &str)> {
    let len = match_str!(text {
        "<!--{_}" => text.find("-->")? + "-->".len(),
        "<{_}" => {
            tag_name(text)?;
            tag_len(text)?
        }
        _ => reference_len(text)?,
    });
    Some(text.split_at(len))
}

/// What precedes the tag, comment or reference `text` ends with, and that itself.
fn split_last(text: &str) -> Option<(&str, &str)> {
    let start = match_str!(text {
        "{_}-->" => text.rfind("<!--")?,
        // A quoted attribute may hold a `<` of its own.
        "{_}>" => text
            .rmatch_indices('<')
            .take(MAX_ATTRIBUTE_ANGLES)
            .map(|(at, _)| at)
            .find(|&at| {
                let tag = &text[at..];
                tag_name(tag).is_some() && tag_len(tag) == Some(tag.len())
            })?,
        "{_};" => {
            let at = text.rfind('&')?;
            (reference_len(&text[at..])? == text.len() - at).then_some(at)?
        }
        _ => return None,
    });
    Some(text.split_at(start))
}

/// How many `<` before a `>` are tried as the one that opened it.
const MAX_ATTRIBUTE_ANGLES: usize = 4;

/// The length of the tag at the start of `text`, past any `>` in a quoted attribute.
fn tag_len(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(at + 1),
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            _ => {}
        }
    }
    None
}

fn reference_len(text: &str) -> Option<usize> {
    let name = text.strip_prefix('&')?;
    let len = name.find(|c: char| !c.is_ascii_alphanumeric() && c != '#')?;
    (len > 0 && name[len..].starts_with(';')).then_some(len + "&;".len())
}

/// Whether what comes before `pos` on its line is code or a formula, so that the word
/// at `pos` does not start its sentence: `` `foo` is ``, `=foo= is`, `$x$ is`, or
/// `` [`foo`](page.md) is ``. A sign with nothing before it opens a line (`== Heading`).
pub(super) fn follows_code(text: &str, pos: usize) -> bool {
    let before = text[..pos].trim_end_matches([' ', '\t']);
    let line = &before[line_start(before, before.len())..];
    let line = match line
        .strip_suffix(')')
        .and_then(|link| link.rsplit_once("]("))
    {
        Some((label, _)) => label,
        None => line,
    };
    line.chars().next_back().is_some_and(|sign| {
        "`=~$".contains(sign)
            && line
                .trim_end_matches(sign)
                .ends_with(|c: char| !c.is_whitespace())
    })
}

/// Whether what stands before `pos` on its line is shown as part of the sentence, so
/// that the word at `pos` does not begin one: code or a formula, a citation, a
/// reference, or a call.
pub(super) fn follows_inline(text: &str, pos: usize) -> bool {
    follows_code(text, pos) || follows_reference(text, pos)
}

/// Whether `pos` is in a name after an `@`: a citation key of Pandoc's, or an account.
///
/// Nobody spells those by a dictionary. An address (`me@example.org`) is not one.
pub(super) fn is_in_key(text: &str, pos: usize) -> bool {
    let Some(before) = text.get(..pos) else {
        return false;
    };
    let head = before.trim_end_matches(|c: char| c.is_alphanumeric() || "_-:.+/".contains(c));
    head.strip_suffix('@')
        .is_some_and(|outside| !outside.ends_with(char::is_alphanumeric))
}

fn follows_reference(text: &str, pos: usize) -> bool {
    let before = text[..pos].trim_end_matches([' ', '\t']);
    let line = &before[line_start(before, before.len())..];
    let last = line.rsplit([' ', '\t']).next().unwrap_or_default();
    // Typst's `@key`.
    if last.len() > 1 && last.starts_with('@') {
        return true;
    }
    match line.chars().next_back() {
        // Typst's `#cite(<key>)`, and any other call: `#gls("x")`.
        Some(')') => before_group(line, '(', ')').is_some_and(|call| {
            let name = call.trim_end_matches(|c: char| c.is_alphanumeric() || "-_.".contains(c));
            name.len() < call.len() && name.ends_with('#')
        }),
        // `\citet[p.~3]{key}`.
        Some('}') => {
            let mut rest = line;
            while let Some(before) =
                before_group(rest, '{', '}').or_else(|| before_group(rest, '[', ']'))
            {
                rest = before;
            }
            let rest = rest.trim_end_matches('*');
            let name = rest.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            name.ends_with('\\') && is_reference(&rest[name.len()..])
        }
        // A footnote `[^1]`, and the citations of Pandoc and Org.
        Some(']') => before_group(line, '[', ']').is_some_and(|before| {
            let inside = &line[before.len() + 1..];
            ["^", "@", "-@", "cite:", "cite/"]
                .iter()
                .any(|sign| inside.starts_with(sign))
        }),
        _ => false,
    }
}

/// Whether the LaTeX command `name` shows something that stands in the sentence.
fn is_reference(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name != "nocite"
        && (name.contains("cite")
            || name.ends_with("ref")
            || name.starts_with("gls")
            || ["ac", "acs", "acl", "acf", "acp", "url", "nolinkurl"].contains(&name.as_str()))
}

/// What is before the group in brackets that `text` ends with.
fn before_group(text: &str, open: char, close: char) -> Option<&str> {
    if !text.ends_with(close) {
        return None;
    }
    let mut depth = 0usize;
    for (at, sign) in text.char_indices().rev() {
        if sign == close {
            depth += 1;
        } else if sign == open {
            depth -= 1;
            if depth == 0 {
                return Some(&text[..at]);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{ends_word, parts_words, starts_word};

    /// Whether `wrd` in `text` is whole, by what is before it and after it.
    fn sides(text: &str) -> (Option<bool>, Option<bool>) {
        let at = text.find("wrd").unwrap();
        (starts_word(text, at), ends_word(text, at + 3))
    }

    #[test]
    fn a_name_after_an_at_sign_is_a_key() {
        for (text, word, expected) in [
            ("As in [@smith2020] we", "smith2020", true),
            ("As in [-@doe:some-book] we", "book", true),
            ("Thanks to @zorblat for", "zorblat", true),
            ("Write to me@zorblat.org now", "zorblat", false),
            ("As in [@doe] zorblat", "zorblat", false),
            ("zorblat", "zorblat", false),
        ] {
            let pos = text.find(word).unwrap();
            assert_eq!(super::is_in_key(text, pos), expected, "{text}");
        }
    }

    #[test]
    fn a_word_after_a_citation_does_not_begin_the_sentence() {
        for (before, follows) in [
            ("@doe ", true),
            ("#cite(<doe>, form: \"prose\") ", true),
            ("#link(\"http://x.io\") ", true),
            ("- #gls(\"x\") ", true),
            ("\\citet{doe} ", true),
            ("\\Citep*[see][p.~3]{doe} ", true),
            ("\\cref{a} ", true),
            ("\\Gls{x} ", true),
            ("[@doe] ", true),
            ("[^1] ", true),
            ("[cite/t:@doe] ", true),
            ("\\nocite{doe} ", false),
            ("\\label{a} ", false),
            ("\\section{", false),
            ("\\begin{quote} ", false),
            ("- [ ] ", false),
            ("(a) ", false),
            ("f(x) ", false),
            ("@ ", false),
            ("@doe\n", false),
            ("} ", false),
            ("}{} ", false),
        ] {
            assert_eq!(
                super::follows_inline(before, before.len()),
                follows,
                "{before:?}"
            );
        }
    }

    #[test]
    fn a_word_that_fills_an_element_is_whole() {
        for text in [
            "<b>wrd</b>",
            "a <b>wrd</b>: b",
            "<a href=\"x>y\">wrd</a>",
            "<a title='a < b'>wrd</a> b",
            "<li><b><i>wrd</i></b></li>",
            "<br>wrd<br>it",
            "<!-- a > b -->wrd<!-- c -->",
            "&nbsp;wrd&mdash;it",
            "&#8220;wrd&#x201D;",
            "&lsquo;wrd&rsquo; b",
            "<img src=x>wrd<sup>2</sup>",
        ] {
            assert_eq!(sides(text), (Some(true), Some(true)), "{text}");
        }
    }

    #[test]
    fn markup_shown_as_a_space_parts_words() {
        for markup in [
            "<br>", "<br/>", "</b><br>", "&nbsp;", "&#160;", "~", "}~", r"\\", r"\,", r"\quad ",
            "][", " #f[", "// c\n",
        ] {
            assert!(parts_words(markup), "{markup}");
        }
        for markup in [
            "<b>",
            "</em>",
            "&shy;",
            "<!-- c -->",
            "~~",
            "**",
            r"\-",
            r"\ss ",
            "](x.org/~a)",
            r"\emph{",
            "}",
            "]",
            "",
        ] {
            assert!(!parts_words(markup), "{markup}");
        }
    }

    #[test]
    fn unclosed_tags_take_no_quadratic_time() {
        let markup = "<b &a".repeat(200_000);
        let started = std::time::Instant::now();
        assert!(!parts_words(&markup));
        // A few milliseconds; minutes when each `<` is followed to the end.
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn a_piece_of_a_word_is_not() {
        for text in [
            "a<b>wrd</b>b",
            "caf&eacute;wrd&#233;",
            "don&rsquo;wrd&rsquo;t",
            "H<sub>wrd</sub>O",
            "19<sup>wrd<sub>2",
            "<code>f()</code>wrd<code>f()</code>",
            "a<wbr>wrd<wbr>b",
            "a&shy;wrd&#173;b",
        ] {
            assert_eq!(sides(text), (Some(false), Some(false)), "{text}");
        }
    }

    #[test]
    fn other_text_is_not_judged() {
        for text in [
            "wrd",
            "a > wrd < b",
            "$x$wrd$x$",
            "a;wrd& b",
            "<wrd",
            "é>wrd<é",
        ] {
            assert_eq!(sides(text), (None, None), "{text}");
        }
    }

    #[test]
    fn a_word_after_code_or_a_formula_does_not_start_its_line() {
        for (before, follows) in [
            ("`foo` ", true),
            ("- ``foo`` ", true),
            ("=foo= ", true),
            ("One.\n$x$ ", true),
            ("[`foo`](a.md) ", true),
            ("[foo](a.md) ", false),
            ("== ", false),
            ("- ", false),
            ("- [ ] ", false),
            ("`foo`\n", false),
            ("", false),
        ] {
            assert_eq!(
                super::follows_code(before, before.len()),
                follows,
                "{before:?}"
            );
        }
    }
}
