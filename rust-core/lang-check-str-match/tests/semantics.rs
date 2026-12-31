//! `match_str!` against the `strip_*` calls it stands for.

use std::borrow::Cow;

use lang_check_str_match::match_str;
use proptest::prelude::*;

/// Every string over `alphabet` of up to `longest` characters.
fn strings(alphabet: &[char], longest: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut from = 0;
    for _ in 0..longest {
        let until = all.len();
        for at in from..until {
            for c in alphabet {
                all.push(format!("{}{c}", all[at]));
            }
        }
        from = until;
    }
    all
}

/// Whether two captures are the same bytes of the same string, not only equal text.
fn same(a: Option<&str>, b: Option<&str>) -> bool {
    a.map(|s| s.as_bytes().as_ptr_range()) == b.map(|s| s.as_bytes().as_ptr_range())
}

fn check_all(text: &str) {
    macro_rules! each {
        ($x:ident $($pattern:tt $prefix:literal $suffix:literal;)*) => {$({
            let by_macro = match_str!(text { $pattern => Some($x), _ => None });
            let by_hand = text
                .strip_prefix($prefix)
                .and_then(|rest| rest.strip_suffix($suffix));
            assert!(
                same(by_macro, by_hand),
                "{} on {text:?}: {by_macro:?}, not {by_hand:?}", $pattern
            );
        })*};
    }
    each! {
        x
        "{x}" "" "";
        "a{x}" "a" "";
        "{x}a" "" "a";
        "a{x}a" "a" "a";
        "aba{x}bab" "aba" "bab";
        "é{x}é" "é" "é";
        "{x}é" "" "é";
        "/{x}/" "/" "/";
        "<!--{x}-->" "<!--" "-->";
        "{{{x}}}" "{" "}";
        "\u{1F600}{x}" "\u{1F600}" "";
    }
    assert_eq!(
        match_str!(text { "aba" => true, _ => false }),
        text == "aba"
    );
    assert_eq!(match_str!(text { "" => true, _ => false }), text.is_empty());
}

#[test]
fn a_capture_is_what_strip_prefix_and_strip_suffix_leave() {
    // é is C3 A9 and è is C3 A8, so they share a byte with each other but not a character.
    for alphabet in [
        ['a', 'b', '/', 'é', 'è'],
        ['<', '!', '-', '>', 'a'],
        ['{', '}', 'a', '\u{1F600}', '\u{1F601}'],
    ] {
        for text in strings(&alphabet, 7) {
            check_all(&text);
        }
    }
}

proptest! {
    #[test]
    fn a_capture_is_what_strip_leaves_of_any_text(
        text in "(a|aba|/|<!--|\\{|é|\u{1F600}|)\\PC*(a|bab|/|-->|\\}|é|)",
    ) {
        check_all(&text);
    }

    #[test]
    fn alternatives_are_or_else(text in "[ab/é]{0,8}") {
        let by_macro = match_str!(&text { "/{x}/" | "/{x}" | "{x}/" => Some(x), _ => None });
        let by_hand = text
            .strip_prefix('/')
            .and_then(|rest| rest.strip_suffix('/'))
            .or_else(|| text.strip_prefix('/'))
            .or_else(|| text.strip_suffix('/'));
        prop_assert!(same(by_macro, by_hand));
    }
}

#[test]
fn optional_text_is_strip_or_keep() {
    for text in strings(&['a', '/', '@', 'é'], 7) {
        let by_macro = match_str!(text { "{?/}{x}{?/}" => x, _ => unreachable!() });
        let by_hand = text.strip_prefix('/').unwrap_or(&text);
        let by_hand = by_hand.strip_suffix('/').unwrap_or(by_hand);
        assert!(
            same(Some(by_macro), Some(by_hand)),
            "{text:?}: {by_macro:?}, {by_hand:?}"
        );

        let by_macro = match_str!(text { "{?@}a{x}" => Some(x), _ => None });
        let by_hand = text.strip_prefix('@').unwrap_or(&text).strip_prefix('a');
        assert!(
            same(by_macro, by_hand),
            "{text:?}: {by_macro:?}, {by_hand:?}"
        );
    }
    // Where the two differ: text is left in when the rest needs it.
    assert_eq!(
        match_str!("ab" { "{?a}a{x}" => Some(x), _ => None }),
        Some("b")
    );
    let plural = |text: &str| match_str!(text { "block{?s}" => true, _ => false });
    assert_eq!(
        ["block", "blocks", "blockss"].map(plural),
        [true, true, false]
    );
}

#[test]
fn arms_are_tried_in_order() {
    let which = |text: &str| {
        match_str!(text {
            "disable-next{rest}" => (1, rest.len()),
            "disable{rest}" if !rest.is_empty() => (2, rest.len()),
            "disable{_}" => (3, 0),
            _ => (4, 0),
        })
    };
    assert_eq!(which("disable-next x"), (1, 2));
    assert_eq!(which("disable x"), (2, 2));
    assert_eq!(which("disable"), (3, 0));
    assert_eq!(which("enable"), (4, 0));
}

#[test]
fn a_guard_is_asked_for_each_alternative() {
    // `/{x}` fits "/a/" too, with a capture the guard turns down.
    let found = match_str!("/a/" { "/{x}" | "{x}/" if !x.ends_with('/') => x, _ => "none" });
    assert_eq!(found, "/a");
    let by_match = match (1, 2) {
        (x, _) | (_, x) if x == 2 => x,
        _ => 0,
    };
    assert_eq!(by_match, 2, "what `match` does");
}

#[test]
fn a_body_can_leave_the_loop_and_the_function() {
    fn collect(words: &[&str]) -> Option<Vec<usize>> {
        let mut found = Vec::new();
        for word in words {
            let number = match_str!(word {
                "#{_}" => continue,
                "end" => break,
                "bad" => return None,
                "n{number}" => number.parse::<usize>().ok()?,
                _ => 0,
            });
            found.push(number);
        }
        Some(found)
    }
    assert_eq!(collect(&["n1", "#x", "y", "end", "bad"]), Some(vec![1, 0]));
    assert_eq!(collect(&["n1", "bad"]), None);
    assert_eq!(collect(&["nx"]), None);
}

#[test]
fn any_kind_of_string_can_be_matched() {
    fn borrowed(text: &str) -> &str {
        match_str!(text.trim() { "a{rest}" => rest, _ => "" })
    }
    let text = String::from(" abc ");
    assert_eq!(borrowed(&text), "bc");
    assert_eq!(match_str!(text { " a{rest}" => rest, _ => "" }), "bc ");
    assert_eq!(match_str!(&text { " a{rest}" => rest, _ => "" }), "bc ");
    let cow = Cow::Borrowed("abc");
    assert_eq!(match_str!(cow { "a{rest}" => rest, _ => "" }), "bc");
    // A temporary lives as long as the arms.
    let length = match_str!(String::from("abc").trim() { "a{rest}" => rest.len(), _ => 0 });
    assert_eq!(length, 2);
}

#[test]
fn a_name_in_a_body_is_the_callers() {
    let subject = 7;
    let rest = "outer";
    assert_eq!(
        match_str!("ab" { "a{x}" => (x, subject), _ => ("", 0) }),
        ("b", 7)
    );
    assert_eq!(match_str!("ab" { "a{_}" => rest, _ => "" }), "outer");
}

#[test]
fn a_body_in_braces_needs_no_comma() {
    let value = match_str!("b" { "a" => { 1 } "b" => { 2 } _ => 3 });
    assert_eq!(value, 2);
}
