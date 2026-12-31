//! What `match_str!` refuses, by the message it refuses it with.

use super::MatchStr;

#[track_caller]
fn refuses(source: &str, message: &str) {
    match syn::parse_str::<MatchStr>(source) {
        Ok(_) => panic!("accepted: {source}"),
        Err(error) => assert!(
            error.to_string().contains(message),
            "{source}: {error}, not {message}"
        ),
    }
}

#[track_caller]
fn accepts(source: &str) {
    if let Err(error) = syn::parse_str::<MatchStr>(source) {
        panic!("{source}: {error}");
    }
}

#[test]
fn the_last_arm_is_the_only_wildcard() {
    refuses(r#"s { "a" => 1 }"#, "the last arm has to be `_");
    refuses("s {}", "the last arm has to be `_");
    refuses(r#"s { _ => 1, "a" => 2 }"#, "after `_` is never reached");
    refuses(
        r#"s { "a" => 1, _ if x => 2, _ => 3 }"#,
        "`_` takes no guard",
    );
}

#[test]
fn a_pattern_has_one_well_formed_capture() {
    refuses(r#"s { "{a}{b}" => 1, _ => 2 }"#, "one capture");
    refuses(r#"s { "a}" => 1, _ => 2 }"#, "without a `{`");
    refuses(r#"s { "a{x" => 1, _ => 2 }"#, "without a `}`");
    refuses(r#"s { "a{?}{x}" => 1, _ => 2 }"#, "names no text");
    for name in ["", "1a", "a b", "type"] {
        let source = format!(r#"s {{ "x{{{name}}}" => 1, _ => 2 }}"#);
        refuses(&source, "is not a capture");
    }
    accepts(r#"s { "\\u{{{hex}}}" => 1, _ => 2 }"#);
}

#[test]
fn alternatives_bind_the_same_name() {
    refuses(r#"s { "a{x}" | "b{y}" => 1, _ => 2 }"#, "the same name");
    refuses(r#"s { "a{x}" | "b" => 1, _ => 2 }"#, "the same name");
    accepts(r#"s { "a{x}" | "b{x}" => 1, _ => 2 }"#);
    accepts(r#"s { "a{_}" | "b" => 1, _ => 2 }"#);
}

#[test]
fn an_arm_that_is_never_reached_is_refused() {
    for (first, second) in [
        ("a", "a"),
        ("a{_}", "a"),
        ("a{_}", "ab{_}"),
        ("{_}b", "a{_}ab"),
        ("a{_}b", "ab"),
        ("{_}", "a"),
    ] {
        refuses(
            &format!(r#"s {{ "{first}" => 1, "{second}" => 2, _ => 3 }}"#),
            "never reached",
        );
        refuses(
            &format!(r#"s {{ "{first}" | "{second}" => 1, _ => 3 }}"#),
            "never reached",
        );
        // A guard may turn down what the pattern takes.
        accepts(&format!(
            r#"s {{ "{first}" if x => 1, "{second}" => 2, _ => 3 }}"#
        ));
    }
    for (first, second) in [
        ("a", "a{_}"),
        ("ab{_}", "a{_}"),
        ("a{_}a", "a"),
        ("a{_}b", "a{_}"),
    ] {
        accepts(&format!(
            r#"s {{ "{first}" => 1, "{second}" => 2, _ => 3 }}"#
        ));
    }
}
