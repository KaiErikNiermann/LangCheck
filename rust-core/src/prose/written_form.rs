//! An engine's findings, adjusted to how the document's format is written.
//!
//! Some formats turn what is typed into the right mark themselves, and some spell a
//! character their own way. An engine reads the source and knows neither.

use std::ops::Range;

use lang_check_str_match::match_str;

use crate::checker::Diagnostic;
use crate::text_util::line_start;

const NO_BREAK_SPACE: char = '\u{a0}';

/// The ways `LaTeX` and babel's German shorthands write a pair of quotes.
///
/// A mark comes before any that is its prefix.
const LATEX_MARKS: [(&str, &str); 4] = [("\"`", "\"'"), ("\"<", "\">"), ("``", "''"), ("`", "'")];

/// Drop what `language` sets right by itself, and write suggestions as it would.
///
/// `text` is the whole document, the offsets are its own, and `language` is canonical.
pub(super) fn adapt(language: &str, text: &str, diagnostics: &mut Vec<Diagnostic>) {
    match language {
        "typst" => diagnostics.retain(|d| !typst_sets_it(text, d) && !is_typst_shorthand(text, d)),
        "latex" | "sweave" => diagnostics.retain(|d| !latex_sets_it(text, d)),
        _ => return,
    }
    for diagnostic in diagnostics {
        write_ties(text, diagnostic);
    }
}

fn found<'a>(text: &'a str, diagnostic: &Diagnostic) -> Option<&'a str> {
    text.get(diagnostic.start_byte as usize..diagnostic.end_byte as usize)
}

/// Write an added no-break space as `~`, which shows in the source where U+00A0 does not.
fn write_ties(text: &str, diagnostic: &mut Diagnostic) {
    if found(text, diagnostic).is_none_or(|found| found.contains(NO_BREAK_SPACE)) {
        return;
    }
    for suggestion in &mut diagnostic.suggestions {
        if suggestion.contains(NO_BREAK_SPACE) {
            *suggestion = suggestion.replace(NO_BREAK_SPACE, "~");
        }
    }
}

const fn is_straight_quote(c: char) -> bool {
    matches!(c, '"' | '\'')
}

const fn is_quote(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '\u{ab}' | '\u{bb}' | '\u{2018}'
            ..='\u{201f}'
                | '\u{2032}'
                | '\u{2033}'
                | '\u{2035}'
                | '\u{2036}'
                | '\u{2039}'
                | '\u{203a}'
                | '\u{ff02}'
                | '\u{ff07}'
    )
}

/// `text` with every kind of quote written the same way.
fn any_quote(text: &str) -> String {
    text.chars()
        .map(|c| if is_quote(c) { '"' } else { c })
        .collect()
}

/// Whether a finding only asks for the sign that Typst prints for a shorthand.
///
/// The shorthands Typst has: <https://typst.app/docs/reference/symbols/#shorthands>.
fn is_typst_shorthand(text: &str, diagnostic: &Diagnostic) -> bool {
    let shown = match found(text, diagnostic) {
        Some("...") => "\u{2026}",
        Some("--") => "\u{2013}",
        Some("---") => "\u{2014}",
        _ => return false,
    };
    !diagnostic.suggestions.is_empty() && diagnostic.suggestions.iter().all(|s| s == shown)
}

/// Whether a finding only asks for the quotes Typst prints for straight ones anyway.
///
/// Told by what is offered, not by the rule's name, which differs in every language.
fn typst_sets_it(text: &str, diagnostic: &Diagnostic) -> bool {
    let Some(found) = found(text, diagnostic) else {
        return false;
    };
    let start = diagnostic.start_byte as usize;
    let wanted = any_quote(found);
    found.contains(is_straight_quote)
        && !diagnostic.suggestions.is_empty()
        && diagnostic
            .suggestions
            .iter()
            .all(|s| !s.contains(is_straight_quote) && any_quote(s) == wanted)
        && !found
            .match_indices(is_straight_quote)
            .any(|(at, _)| is_escaped(text, start + at))
        && smart_quotes_on(&text[..start])
}

/// Whether a backslash makes the character at `at` literal.
fn is_escaped(text: &str, at: usize) -> bool {
    text[..at].bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// Whether Typst still sets quotes after `before`, by the last `#set smartquote` in it.
///
/// A scan of the source: it does not see where the block holding a rule ends, a rule
/// in a comment or raw text, or one made in an imported file. The first two keep
/// findings that could go.
fn smart_quotes_on(before: &str) -> bool {
    before
        .rmatch_indices("smartquote")
        .filter(|&(at, _)| before[..at].trim_end().ends_with("set"))
        .find_map(|(at, name)| enabled_argument(&before[at + name.len()..]))
        .unwrap_or(true)
}

/// The value of `enabled:` among the arguments `after` opens with.
fn enabled_argument(after: &str) -> Option<bool> {
    let arguments = after.trim_start().strip_prefix('(')?;
    let mut depth = 0usize;
    let end = arguments.find(|c| match c {
        '(' => {
            depth += 1;
            false
        }
        ')' if depth > 0 => {
            depth -= 1;
            false
        }
        c => c == ')',
    })?;
    let value = arguments[..end]
        .split_once("enabled")?
        .1
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    match_str!(value {
        "false{_}" => Some(false),
        "true{_}" => Some(true),
        _ => None,
    })
}

/// Whether a finding is about one of a pair of quotes written the `LaTeX` way.
///
/// A mark without a partner in its paragraph is not one, so what is said of it stays.
fn latex_sets_it(text: &str, diagnostic: &Diagnostic) -> bool {
    let Some(found) = found(text, diagnostic) else {
        return false;
    };
    // Anything offered besides quotes is about something else.
    if found.is_empty()
        || !found.contains(['"', '\'', '`', '<', '>'])
        || !diagnostic
            .suggestions
            .iter()
            .all(|s| s.chars().all(is_quote))
    {
        return false;
    }
    let start = diagnostic.start_byte as usize;
    let paragraph = paragraph_around(text, start);
    let from = start - paragraph.start;
    let to = from + found.len();
    paired_marks(&text[paragraph])
        .iter()
        .any(|mark| mark.start <= from && to <= mark.end)
}

/// The lines around `at` that no blank line parts from it.
fn paragraph_around(text: &str, at: usize) -> Range<usize> {
    let is_blank = |line: &&str| line.trim().is_empty();
    let line_start = line_start(text, at);
    let above: usize = text[..line_start]
        .split_inclusive('\n')
        .rev()
        .take_while(|line| !is_blank(line))
        .map(str::len)
        .sum();
    let below: usize = text[line_start..]
        .split_inclusive('\n')
        .take_while(|line| !is_blank(line))
        .map(str::len)
        .sum();
    line_start - above..line_start + below
}

/// Where the quote marks of `paragraph` that have a partner are.
fn paired_marks(paragraph: &str) -> Vec<Range<usize>> {
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut paired = Vec::new();
    let mut at = 0;
    while let Some(next) = paragraph[at..].chars().next() {
        let rest = &paragraph[at..];
        if next == '\\' {
            // An accent such as `\'e`, or an escape: not a quote mark.
            at += 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
        } else if next == '%' {
            at += rest.find('\n').unwrap_or(rest.len());
        } else if let Some(depth) = open
            .iter()
            .rposition(|&(_, kind)| closes(paragraph, at, LATEX_MARKS[kind].1))
        {
            let (from, kind) = open[depth];
            open.truncate(depth);
            let (opener, closer) = LATEX_MARKS[kind];
            paired.push(from..from + opener.len());
            paired.push(at..at + closer.len());
            at += closer.len();
        } else if let Some(kind) = opened_at(rest) {
            open.push((at, kind));
            at += LATEX_MARKS[kind].0.len();
        } else {
            at += next.len_utf8();
        }
    }
    paired
}

fn opened_at(rest: &str) -> Option<usize> {
    // A straight quote in front of two backticks is not babel's mark.
    if rest.starts_with("\"``") {
        return None;
    }
    LATEX_MARKS
        .iter()
        .position(|(opener, _)| rest.starts_with(opener))
}

/// Whether `closer` stands at `at`, and is not the apostrophe of a word like `don't`.
fn closes(paragraph: &str, at: usize, closer: &str) -> bool {
    let is_letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    paragraph[at..].starts_with(closer)
        && !(closer == "'"
            && is_letter(paragraph[..at].chars().next_back())
            && is_letter(paragraph[at + 1..].chars().next()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finding on the `nth` occurrence of `on`.
    fn finding(text: &str, on: &str, nth: usize, suggestions: &[&str]) -> Diagnostic {
        let (start, _) = text.match_indices(on).nth(nth).expect("the text holds it");
        Diagnostic {
            start_byte: u32::try_from(start).unwrap(),
            end_byte: u32::try_from(start + on.len()).unwrap(),
            suggestions: suggestions.iter().map(ToString::to_string).collect(),
            ..Diagnostic::default()
        }
    }

    fn kept(language: &str, text: &str, on: &str, nth: usize, suggestions: &[&str]) -> bool {
        let mut diagnostics = vec![finding(text, on, nth, suggestions)];
        adapt(language, text, &mut diagnostics);
        !diagnostics.is_empty()
    }

    #[test]
    fn typst_sets_straight_quotes_and_apostrophes() {
        let text = "Grüße: \"Hallo\" und 'Welt' für Peter's Hund.";
        for (on, nth, suggestions) in [
            ("\"", 0, &["„", "»"][..]),
            ("\"", 1, &["“", "«"]),
            ("\"Hallo\"", 0, &["“Hallo”", "«Hallo»"]),
            ("'Welt'", 0, &["‚Welt‘", "„Welt“"]),
            ("'", 2, &["’"]),
        ] {
            assert!(!kept("typst", text, on, nth, suggestions), "{on} {nth}");
            assert!(kept("markdown", text, on, nth, suggestions), "{on} {nth}");
        }
    }

    #[test]
    fn typst_keeps_what_it_does_not_set_right() {
        // Unpaired, another change too, and a curly quote of the wrong language.
        assert!(kept("typst", "Er rief \"Halt.", "\"", 0, &[]));
        assert!(kept("typst", "a \"teh\" b", "\"teh\"", 0, &["“the”"]));
        assert!(kept("typst", "a “Hallo” b", "“", 0, &["„"]));
        assert!(kept("typst", "a \" b", "\"", 0, &["'"]));
        // Escaped, so printed as it is.
        assert!(kept("typst", "a \\\"x b", "\"", 0, &["“"]));
    }

    #[test]
    fn typst_prints_its_shorthands_itself() {
        let text = "Wait... pages 5--6---no.";
        for (on, shown) in [("...", "\u{2026}"), ("--", "\u{2013}"), ("---", "\u{2014}")] {
            assert!(!kept("typst", text, on, 0, &[shown]), "{on}");
            assert!(kept("markdown", text, on, 0, &[shown]), "{on}");
        }
        // Another sign, a space that is missing, and nothing to put there.
        assert!(kept("typst", text, "--", 0, &["\u{2014}"]));
        assert!(kept("typst", text, "...", 0, &["\u{a0}\u{2026}"]));
        assert!(kept("typst", text, "...", 0, &[]));
    }

    #[test]
    fn typst_without_smart_quotes_keeps_the_finding() {
        let off = "#set smartquote(enabled: false)\n\"a\"";
        let spaced = "#set  smartquote ( quotes: (\"(\", \")\"), enabled : false )\n\"a\"";
        for text in [off, spaced] {
            let last = text.matches('"').count() - 1;
            assert!(kept("typst", text, "\"", last, &["”"]), "{text}");
        }
        let on_again = "#set smartquote(enabled: false)\n#set smartquote(enabled: true)\n\"a\"";
        assert!(!kept("typst", on_again, "\"", 0, &["“"]));
        let other = "#set smartquote(quotes: \"()\")\n\"a\"";
        assert!(!kept("typst", other, "\"", 2, &["“"]));
        let before = "\"a\" #set smartquote(enabled: false)";
        assert!(!kept("typst", before, "\"", 0, &["“"]));
    }

    #[test]
    fn latex_quote_marks_are_not_findings() {
        for (text, on, nth, suggestions) in [
            ("Grüße, ``Hallo'' Welt.", "``", 0, &["“"][..]),
            ("Grüße, ``Hallo'' Welt.", "'", 0, &[]),
            ("Grüße, ``Hallo'' Welt.", "'", 1, &[]),
            ("a ``I don't know'' b", "''", 0, &["\"", "“"]),
            ("He said `hello' to me.", "'", 0, &[]),
            ("He said `don't' to me.", "'", 1, &[]),
            ("Er sagte \"`Hallo\"' zu mir.", "\"", 0, &["„", "»"]),
            ("Er sagte \"`Hallo\"' zu mir.", "'", 0, &[]),
            ("Er sagte \"<Hallo\"> zu mir.", "\"", 0, &["„"]),
            ("``a `b''' c", "'", 0, &[]),
            ("``the dogs' bones''.", "'", 1, &[]),
            ("``over\ntwo lines''.", "''", 0, &["”"]),
        ] {
            for language in ["latex", "sweave"] {
                assert!(!kept(language, text, on, nth, suggestions), "{text} {on}");
            }
            assert!(kept("markdown", text, on, nth, suggestions), "{text}");
        }
    }

    #[test]
    fn latex_keeps_straight_and_unpaired_quotes() {
        for (text, on, nth, suggestions) in [
            ("He said \"hello\" to me.", "\"hello\"", 0, &["“hello”"][..]),
            ("He said \"hello to me.", "\"", 0, &[]),
            ("He said ``hello without an end.", "``", 0, &["“"]),
            ("He said hello'' without a start.", "'", 0, &[]),
            ("He said ``hello and don't go.", "``", 0, &["“"]),
            ("``one\n\ntwo''", "``", 0, &["“"]),
            ("a ``b % c''\nd", "``", 0, &["“"]),
            ("a \\`a la mode' b", "'", 0, &[]),
            // Something else is wrong where the mark is.
            ("``a'' b", "''", 0, &["'',"]),
        ] {
            assert!(kept("latex", text, on, nth, suggestions), "{text} {on}");
        }
    }

    #[test]
    fn an_added_no_break_space_is_written_as_a_tie() {
        for (language, written) in [
            ("typst", "z.~B."),
            ("latex", "z.~B."),
            ("sweave", "z.~B."),
            ("markdown", "z.\u{a0}B."),
            ("html", "z.\u{a0}B."),
        ] {
            let text = "Äpfel, z.B. Birnen";
            let mut diagnostics = vec![finding(text, "z.B.", 0, &["z.\u{a0}B."])];
            adapt(language, text, &mut diagnostics);
            assert_eq!(diagnostics[0].suggestions, [written], "{language}");
        }
    }

    #[test]
    fn other_spaces_and_those_already_there_stay() {
        for (on, suggestion) in [("5km", "5\u{202f}km"), ("5\u{a0}k m", "5\u{a0}km")] {
            let mut diagnostics = vec![finding(on, on, 0, &[suggestion])];
            adapt("typst", on, &mut diagnostics);
            assert_eq!(diagnostics[0].suggestions, [suggestion]);
        }
    }
}
