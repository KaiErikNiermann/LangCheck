//! The English forms of a word that inflects like another one.
//!
//! `blorpfer/refer` in a language's dictionary file says that `blorpfer` behaves like
//! `refer`. The rules alone cannot tell `occurred` from `occured`, but harper's word list
//! can: it has `referred` and not `refered`, so the new word doubles its consonant too.
//! Each form is built for the model, looked up, and only then built for the new word.
//!
//! What no rule builds (`wrote`) is not carried over; those forms are listed by hand.

use super::inflection::{Origin, expand};
use super::{CURATED, is_vowel};
use harper_core::spell::Dictionary as _;

/// The endings a verb takes, and the ones of an adjective.
const VERB: [&str; 2] = ["ed", "ing"];
const ADJECTIVE: [&str; 2] = ["er", "est"];

/// The forms of `word` when it inflects like `model`, or `None` for a model that is no
/// known word. `word` keeps its capitals.
#[must_use]
pub fn forms_like(word: &str, model: &str) -> Option<Vec<String>> {
    if !known(model) {
        return None;
    }
    let model = model.to_lowercase();
    let mut forms = plurals_like(word, &model);
    forms.extend(VERB.iter().flat_map(|end| endings_like(word, &model, end)));
    // `refer` has a `referrer` and is no adjective: the comparative needs the superlative.
    if !endings_like(word, &model, "est").is_empty() {
        forms.extend(
            ADJECTIVE
                .iter()
                .flat_map(|end| endings_like(word, &model, end)),
        );
    }
    forms.sort_unstable();
    forms.dedup();
    Some(forms)
}

fn known(word: &str) -> bool {
    CURATED.contains_word_str(word)
}

/// The plural or plurals, which are also the `-s` form of a verb.
fn plurals_like(word: &str, model: &str) -> Vec<String> {
    let Ok(of_model) = expand([model], Origin::Chosen) else {
        return Vec::new();
    };
    of_model
        .iter()
        .filter(|form| known(form) && !VERB.iter().any(|end| form.ends_with(end)))
        .filter_map(|form| {
            if *form == with_s(model) {
                return Some(with_s(word));
            }
            // `mouse` to `mice`: what changes at the end of one changes at the end of the other.
            let shared: usize = model
                .chars()
                .zip(form.chars())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len_utf8())
                .sum();
            let beginning = word.strip_suffix(&model[shared..])?;
            Some(format!("{beginning}{}", &form[shared..]))
        })
        .collect()
}

/// `word` with a regular `-s`.
fn with_s(word: &str) -> String {
    let lower = word.to_lowercase();
    if let Some(beginning) = ends_in_consonant_y(word) {
        return format!("{beginning}ies");
    }
    if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|end| lower.ends_with(end))
    {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

/// `word` with `end`, spelled the ways the model is known with it.
fn endings_like(word: &str, model: &str, end: &str) -> Vec<String> {
    [false, true]
        .into_iter()
        .filter(|&doubled| {
            // `planed` is a form of `plane`, and says nothing about `plan`.
            let of_another = !doubled && known(&format!("{model}e"));
            !of_another && with_ending(model, end, doubled).is_some_and(|form| known(&form))
        })
        .filter_map(|doubled| {
            with_ending(word, end, doubled).or_else(|| with_ending(word, end, false))
        })
        .collect()
}

/// `word` with `end`, its last consonant doubled or not. `None` when there is none to double.
fn with_ending(word: &str, end: &str, doubled: bool) -> Option<String> {
    let mut before = word.chars().rev().flat_map(char::to_lowercase);
    let (last, second) = (before.next()?, before.next()?);
    if doubled {
        let can_double = !is_vowel(last) && !matches!(last, 'w'..='y') && is_vowel(second);
        return can_double.then(|| format!("{word}{last}{end}"));
    }
    if last == 'e' {
        let keeps_e = end == "ing" && matches!(second, 'e' | 'o' | 'y');
        return Some(if keeps_e {
            format!("{word}{end}")
        } else {
            format!("{}{end}", &word[..word.len() - 1])
        });
    }
    if end != "ing"
        && let Some(beginning) = ends_in_consonant_y(word)
    {
        return Some(format!("{beginning}i{end}"));
    }
    Some(format!("{word}{end}"))
}

/// What comes before the `y` of a word like `category`.
fn ends_in_consonant_y(word: &str) -> Option<&str> {
    let beginning = word.strip_suffix('y')?;
    beginning
        .chars()
        .next_back()
        .is_some_and(|c| !is_vowel(c.to_ascii_lowercase()))
        .then_some(beginning)
}

#[cfg(test)]
mod tests {
    use super::forms_like;

    #[test]
    fn a_verb_doubles_its_consonant_when_the_model_does() {
        for (word, model, forms) in [
            (
                "blorpfer",
                "refer",
                &["blorpferred", "blorpferring", "blorpfers"][..],
            ),
            ("blorb", "stab", &["blorbed", "blorbing", "blorbs"]),
            (
                "blorpen",
                "happen",
                &["blorpened", "blorpening", "blorpens"],
            ),
            ("zorbake", "bake", &["zorbaked", "zorbakes", "zorbaking"]),
            ("zorbify", "walk", &["zorbified", "zorbifies", "zorbifying"]),
        ] {
            assert_eq!(forms_like(word, model).unwrap(), forms, "{word}/{model}");
        }
    }

    #[test]
    fn a_form_of_another_word_is_not_taken_for_the_models() {
        // `planed` is known, from `plane`.
        assert_eq!(
            forms_like("blorpan", "plan").unwrap(),
            ["blorpanned", "blorpanning", "blorpans"]
        );
    }

    #[test]
    fn a_noun_gets_the_plural_of_the_model() {
        for (word, model, forms) in [
            ("Kubernetix", "box", &["Kubernetixes"][..]),
            ("blorpmouse", "mouse", &["blorpmice"]),
            ("Zorbdex", "index", &["Zorbdexes", "Zorbdices"]),
            ("zorbchild", "child", &["zorbchildren"]),
            ("quuxware", "software", &[]),
        ] {
            let got = forms_like(word, model).unwrap();
            for form in forms {
                assert!(
                    got.contains(&(*form).to_string()),
                    "{word}/{model}: {got:?}"
                );
            }
            assert!(
                !got.contains(&format!("{word}s")),
                "{word}/{model}: {got:?}"
            );
        }
    }

    #[test]
    fn an_adjective_is_compared() {
        assert_eq!(
            forms_like("zorbig", "big").unwrap(),
            ["zorbigger", "zorbiggest"]
        );
    }

    #[test]
    fn a_model_nobody_knows_gives_no_answer() {
        assert_eq!(forms_like("quux", "blorpqux"), None);
    }
}
