//! The forms a new word takes, listed for the editor to show.
//!
//! spellbook can only say whether a word is accepted (0.4.2 has `check` and no
//! listing), so the candidates are built here from the affix rules of the `.aff` file
//! and the flags of the model word, and each one is then asked of the dictionary. That
//! makes building too many harmless: a rule read too loosely costs a lookup, never a
//! wrong form. Compounds cannot be listed, so these are inflections and affixes only.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use super::like::{WordsLike, umlaut_plurals};

/// More than any entry of a real dictionary has (the German one has hundreds), and
/// enough to end a pathological `.aff` whose rules multiply with each other.
const MAX_CANDIDATES: usize = 5_000;

/// A flag of any of Hunspell's `FLAG` types.
type Flag = u64;

#[derive(Debug, Clone, Copy, Default)]
enum FlagType {
    #[default]
    Single,
    Long,
    Number,
}

/// One character of a condition: `a`, `.`, `[abc]` or `[^abc]`.
#[derive(Debug)]
struct Unit {
    negated: bool,
    any: bool,
    of: Vec<char>,
}

impl Unit {
    fn matches(&self, c: char) -> bool {
        self.any || (self.of.contains(&c) != self.negated)
    }
}

#[derive(Debug)]
struct Rule {
    strip: String,
    add: String,
    /// The flags the affixed form has in turn.
    then: Vec<Flag>,
    condition: Vec<Unit>,
}

#[derive(Debug)]
struct Affix {
    /// Whether it combines with an affix at the other end.
    cross: bool,
    rules: Vec<Rule>,
}

/// The affixes of an `.aff` file.
#[derive(Debug, Default)]
pub(super) struct AffixRules {
    flag_type: FlagType,
    /// The `AF` lines: an entry then names its flags by their number, from 1.
    aliases: Vec<String>,
    prefixes: HashMap<Flag, Affix>,
    suffixes: HashMap<Flag, Affix>,
}

/// A form with a suffix, waiting for what else goes on it.
struct Suffixed {
    form: String,
    then: Vec<Flag>,
    cross: bool,
}

impl AffixRules {
    pub(super) fn parse(aff: &str) -> Self {
        let mut rules = Self::default();
        // Both say how flags are written, and may come after the first rule.
        let mut aliases_header = false;
        for line in aff.lines() {
            let mut fields = line.split_whitespace();
            match fields.next() {
                Some("FLAG") => match fields.next() {
                    Some("long") => rules.flag_type = FlagType::Long,
                    Some("num") => rules.flag_type = FlagType::Number,
                    _ => {}
                },
                Some("AF") if !aliases_header => aliases_header = true,
                Some("AF") => rules
                    .aliases
                    .push(fields.next().unwrap_or_default().to_string()),
                _ => {}
            }
        }
        for line in aff.lines() {
            rules.parse_affix(line);
        }
        rules
    }

    fn parse_affix(&mut self, line: &str) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (suffix, flag, second, third) = match fields.as_slice() {
            [kind @ ("PFX" | "SFX"), flag, second, third, ..] => {
                (*kind == "SFX", *flag, *second, *third)
            }
            _ => return,
        };
        let Some(&flag) = self.flags(flag).first() else {
            return;
        };
        let condition = fields.get(4).copied().unwrap_or(".");
        let (add, then) = third.split_once('/').unwrap_or((third, ""));
        let none = |text: &str| if text == "0" { "" } else { text }.to_string();
        let rule = Rule {
            strip: none(second),
            add: none(add),
            then: self.entry_flags(then),
            condition: parse_condition(condition),
        };
        let affixes = if suffix {
            &mut self.suffixes
        } else {
            &mut self.prefixes
        };
        // The first line of an affix is its header: `SFX S Y 2`.
        if let Some(affix) = affixes.get_mut(&flag) {
            affix.rules.push(rule);
        } else {
            affixes.insert(
                flag,
                Affix {
                    cross: second == "Y",
                    rules: Vec::new(),
                },
            );
        }
    }

    /// The flags written as `text`, by the `FLAG` type of the file.
    fn flags(&self, text: &str) -> Vec<Flag> {
        match self.flag_type {
            FlagType::Single => text.chars().map(Flag::from).collect(),
            FlagType::Long => text
                .chars()
                .collect::<Vec<_>>()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|two| (Flag::from(two[0]) << 32) | Flag::from(two[1]))
                .collect(),
            FlagType::Number => text
                .split(',')
                .filter_map(|n| n.trim().parse().ok())
                .collect(),
        }
    }

    /// The flags of an entry or a rule, which may be the number of an `AF` line.
    fn entry_flags(&self, text: &str) -> Vec<Flag> {
        if self.aliases.is_empty() {
            return self.flags(text);
        }
        let alias = text.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        alias
            .and_then(|at| self.aliases.get(at))
            .map_or_else(Vec::new, |flags| self.flags(flags))
    }

    /// Adds to `into` what `stem` with `flags` could be: with a suffix or two, with a
    /// prefix, and with both.
    fn expand(&self, stem: &str, flags: &str, into: &mut HashSet<String>) {
        let flags = self.entry_flags(flags);
        let mut suffixed = Vec::new();
        self.suffix(stem, &flags, true, &mut suffixed);
        for index in 0..suffixed.len() {
            let Suffixed { form, then, cross } = &suffixed[index];
            let (form, then, cross) = (form.clone(), then.clone(), *cross);
            self.suffix(&form, &then, cross, &mut suffixed);
            if suffixed.len() >= MAX_CANDIDATES {
                break;
            }
        }
        let bare = Suffixed {
            form: stem.to_string(),
            then: Vec::new(),
            cross: true,
        };
        for (index, base) in std::iter::once(&bare).chain(&suffixed).enumerate() {
            if into.len() >= MAX_CANDIDATES {
                return;
            }
            if index > 0 {
                into.insert(base.form.clone());
            }
            for flag in flags.iter().chain(&base.then) {
                let Some(prefix) = self.prefixes.get(flag) else {
                    continue;
                };
                if index > 0 && !(prefix.cross && base.cross) {
                    continue;
                }
                into.extend(prefix.rules.iter().filter_map(|rule| {
                    let rest = base.form.strip_prefix(&rule.strip)?;
                    let mut start = base.form.chars();
                    rule.condition
                        .iter()
                        .all(|unit| start.next().is_some_and(|c| unit.matches(c)))
                        .then(|| format!("{}{rest}", rule.add))
                }));
            }
        }
    }

    fn suffix(&self, stem: &str, flags: &[Flag], cross: bool, into: &mut Vec<Suffixed>) {
        for affix in flags.iter().filter_map(|flag| self.suffixes.get(flag)) {
            for rule in &affix.rules {
                if into.len() >= MAX_CANDIDATES {
                    return;
                }
                let Some(rest) = stem.strip_suffix(&rule.strip) else {
                    continue;
                };
                let mut end = stem.chars().rev();
                if rule
                    .condition
                    .iter()
                    .rev()
                    .all(|unit| end.next().is_some_and(|c| unit.matches(c)))
                {
                    into.push(Suffixed {
                        form: format!("{rest}{}", rule.add),
                        then: rule.then.clone(),
                        cross: cross && affix.cross,
                    });
                }
            }
        }
    }
}

fn parse_condition(text: &str) -> Vec<Unit> {
    let mut units = Vec::new();
    // A lone `.` stands for no condition, and matches an empty stem too.
    if text == "." {
        return units;
    }
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let unit = if c == '[' {
            let mut of: Vec<char> = chars.by_ref().take_while(|&c| c != ']').collect();
            let negated = of.first() == Some(&'^');
            if negated {
                of.remove(0);
            }
            Unit {
                negated,
                any: false,
                of,
            }
        } else {
            Unit {
                negated: false,
                any: c == '.',
                of: vec![c],
            }
        };
        units.push(unit);
    }
    units
}

/// The first `max` of `candidates` that are `accepted`, and whether there are more.
///
/// Stops as soon as it knows, since asking the dictionary is what costs.
#[must_use]
pub fn pick_forms(
    word: &str,
    candidates: impl IntoIterator<Item = String>,
    max: usize,
    accepted: impl Fn(&str) -> bool,
) -> (Vec<String>, bool) {
    let mut candidates: Vec<String> = candidates.into_iter().collect();
    most_different_first(word, &mut candidates);
    // `LehrerIn` beside `Lehrerin` says nothing new.
    let mut seen = HashSet::from([word.to_lowercase()]);
    let mut forms: Vec<String> = candidates
        .into_iter()
        .filter(|form| {
            let lower = form.to_lowercase();
            let new = is_of_use_alone(word, form) && !seen.contains(&lower) && accepted(form);
            if new {
                seen.insert(lower);
            }
            new
        })
        .take(max + 1)
        .collect();
    let more = forms.len() > max;
    forms.truncate(max);
    (forms, more)
}

/// Whether `form` is one a reader would write by itself.
///
/// A dictionary of a language with compounds also has the parts of them, `-haus` and
/// `Haus-`, which the checker takes since it splits a word at its hyphens. A noun in
/// lower case is such a part too.
fn is_of_use_alone(word: &str, form: &str) -> bool {
    let lowered = word.starts_with(char::is_uppercase) && form.starts_with(char::is_lowercase);
    !(form.starts_with('-') || form.ends_with('-') || lowered)
}

/// The order forms are shown in: those that differ most from the word first, since
/// they say best whether the model was the right one (`Zorbhäuser` before
/// `Zorbhauses`).
fn most_different_first(word: &str, forms: &mut [String]) {
    // The letters of both after the beginning they share.
    let difference = |form: &str| {
        let shared = word
            .chars()
            .zip(form.chars())
            .take_while(|(a, b)| a == b)
            .count();
        word.chars().count() + form.chars().count() - 2 * shared
    };
    forms.sort_by_cached_key(|form| (std::cmp::Reverse(difference(form)), form.clone()));
}

/// What listing the forms of a `WordsLike` needs, built when first asked for.
#[derive(Debug)]
pub(super) struct FormIndex {
    rules: AffixRules,
    /// The flags each new word has in the dictionary.
    flags: HashMap<String, Vec<String>>,
    /// The words and models as listed.
    pairs: HashSet<(String, String)>,
}

impl WordsLike {
    fn index(&self) -> &FormIndex {
        self.index.get_or_init(|| {
            let mut flags: HashMap<String, Vec<String>> = HashMap::new();
            for line in &self.lines {
                if let Some((word, of_word)) = line.split_once('/') {
                    flags
                        .entry(word.to_string())
                        .or_default()
                        .push(of_word.to_string());
                }
            }
            FormIndex {
                rules: AffixRules::parse(&self.aff),
                flags,
                pairs: self.pairs.iter().cloned().collect(),
            }
        })
    }

    /// The first `max` forms of `word`, listed with `model`, that `accepted` holds of,
    /// and whether there are more. None for a pair that is not in the list.
    #[must_use]
    pub fn forms(
        &self,
        word: &str,
        model: &str,
        max: usize,
        accepted: impl Fn(&str) -> bool,
    ) -> (Vec<String>, bool) {
        let index = self.index();
        if !index.pairs.contains(&(word.to_string(), model.to_string())) {
            return (Vec::new(), false);
        }
        let mut candidates = HashSet::new();
        let plurals = umlaut_plurals(word, model)
            .into_iter()
            .map(|(word, _)| word);
        for stem in std::iter::once(word.to_string()).chain(plurals) {
            let Some(flags) = index.flags.get(&stem) else {
                continue;
            };
            // The umlaut plural is a form itself.
            candidates.insert(stem.clone());
            for of_stem in flags {
                index.rules.expand(&stem, of_stem, &mut candidates);
            }
        }
        pick_forms(word, candidates, max, |form| {
            self.accepts(form) && accepted(form)
        })
    }
}

/// The cell `WordsLike` keeps its index in.
pub(super) type LazyFormIndex = OnceLock<FormIndex>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packs::{PackSource, ResolvedPack};

    fn expanded(aff: &str, stem: &str, flags: &str) -> Vec<String> {
        let mut into = HashSet::new();
        AffixRules::parse(aff).expand(stem, flags, &mut into);
        let mut forms: Vec<_> = into.into_iter().collect();
        forms.sort();
        forms
    }

    /// Every form built from `aff` is one spellbook accepts for the entry, and the
    /// ones wanted are among them.
    fn agrees_with_spellbook(aff: &str, entry: &str, wanted: &[&str]) {
        let dictionary = spellbook::Dictionary::new(aff, &format!("1\n{entry}\n")).unwrap();
        let (stem, flags) = entry.split_once('/').unwrap();
        let forms = expanded(aff, stem, flags);
        for form in wanted {
            assert!(forms.iter().any(|f| f == form), "{form} not in {forms:?}");
            assert!(dictionary.check(form), "spellbook rejects {form}");
        }
    }

    #[test]
    fn suffixes_keep_to_their_conditions_and_strip() {
        let aff = "SET UTF-8\nSFX A Y 3\nSFX A 0 s [^sy]\nSFX A y ies [^aeiou]y\nSFX A 0 es s\n";
        assert_eq!(expanded(aff, "cat", "A"), ["cats"]);
        assert_eq!(expanded(aff, "fly", "A"), ["flies"]);
        assert_eq!(expanded(aff, "gas", "A"), ["gases"]);
        assert_eq!(expanded(aff, "day", "A"), [] as [&str; 0]);
    }

    #[test]
    fn a_prefix_combines_with_a_suffix_only_when_both_allow_it() {
        let aff = "SET UTF-8\nPFX U Y 1\nPFX U 0 un .\nSFX S Y 1\nSFX S 0 s .\n\
            SFX D N 1\nSFX D 0 ed .\n";
        assert_eq!(
            expanded(aff, "lock", "USD"),
            ["locked", "locks", "unlock", "unlocks"]
        );
        agrees_with_spellbook(aff, "lock/USD", &["unlocks", "locked", "unlock"]);
    }

    #[test]
    fn every_flag_type_is_read() {
        let long = "SET UTF-8\nFLAG long\nSFX Aa Y 1\nSFX Aa 0 s .\n";
        agrees_with_spellbook(long, "cat/Aa", &["cats"]);
        let numbers = "SET UTF-8\nFLAG num\nSFX 1001 Y 1\nSFX 1001 0 s .\n";
        agrees_with_spellbook(numbers, "cat/7,1001", &["cats"]);
        let utf8 = "SET UTF-8\nFLAG UTF-8\nSFX ü Y 1\nSFX ü 0 s .\n";
        agrees_with_spellbook(utf8, "cat/ü", &["cats"]);
    }

    #[test]
    fn aliases_and_continuation_classes_are_followed() {
        let aliases = "SET UTF-8\nAF 2\nAF S\nAF D\nSFX S Y 1\nSFX S 0 s .\n\
            SFX D Y 1\nSFX D 0 ed/1 .\n";
        assert_eq!(expanded(aliases, "walk", "2"), ["walked", "walkeds"]);
        let twice = "SET UTF-8\nPFX U Y 1\nPFX U 0 un .\nSFX B Y 1\nSFX B 0 able/SU .\n\
            SFX S Y 1\nSFX S 0 s .\n";
        agrees_with_spellbook(
            twice,
            "drink/B",
            &["drinkable", "drinkables", "undrinkable"],
        );
    }

    const AFF: &str = "SET UTF-8\nSFX S Y 2\nSFX S 0 es .\nSFX S 0 en .\n\
        SFX P Y 2\nSFX P aus äuser aus\nSFX P aus äusern aus\n";
    const DIC: &str = "4\nHaus/SP\nMann/S\nMänner/N\nBlank\n";

    fn like(pairs: &[(&str, &str)]) -> WordsLike {
        let dir = tempfile::tempdir().unwrap();
        let pack = ResolvedPack {
            language: "de".to_string(),
            stem: "de_DE".to_string(),
            aff: dir.path().join("de_DE.aff"),
            dic: dir.path().join("de_DE.dic"),
            source: PackSource::Configured,
        };
        std::fs::write(&pack.aff, format!("{AFF}SFX N Y 1\nSFX N 0 n .\n")).unwrap();
        std::fs::write(&pack.dic, DIC).unwrap();
        let pairs: Vec<_> = pairs
            .iter()
            .map(|(word, model)| ((*word).to_string(), (*model).to_string()))
            .collect();
        WordsLike::new(&pack, &pairs).unwrap().0
    }

    #[test]
    fn the_forms_most_unlike_the_word_come_first_and_stop_at_the_bound() {
        let words = like(&[("Zorbhaus", "Haus")]);
        let (forms, more) = words.forms("Zorbhaus", "Haus", 3, |_| true);
        assert_eq!(forms, ["Zorbhäusern", "Zorbhäuser", "Zorbhausen"]);
        assert!(more);
        let (forms, more) = words.forms("Zorbhaus", "Haus", 4, |_| true);
        assert_eq!((forms.len(), more), (4, false));
    }

    #[test]
    fn an_umlaut_plural_and_its_forms_are_listed() {
        let words = like(&[("Zorbmann", "Mann")]);
        let (forms, _) = words.forms("Zorbmann", "Mann", 10, |_| true);
        assert!(forms.contains(&"Zorbmänner".to_string()), "{forms:?}");
        assert!(forms.contains(&"Zorbmännern".to_string()), "{forms:?}");
    }

    #[test]
    fn only_what_the_checker_accepts_is_shown() {
        let words = like(&[("Zorbhaus", "Haus")]);
        let (forms, more) = words.forms("Zorbhaus", "Haus", 3, |form| form != "Zorbhäusern");
        assert_eq!(forms, ["Zorbhäuser", "Zorbhausen", "Zorbhauses"]);
        assert!(!more);
        assert!(forms.iter().all(|form| words.accepts(form)));
    }

    #[test]
    fn the_parts_of_compounds_are_not_shown() {
        let candidates = ["-zorbs", "Zorbs-", "zorbes", "Zorbes"].map(String::from);
        assert_eq!(
            pick_forms("Zorb", candidates, 3, |_| true),
            (vec!["Zorbes".to_string()], false)
        );
    }

    #[test]
    fn a_line_that_brings_no_forms_has_none() {
        let words = like(&[("Zorbhaus", "Blank"), ("Quux", "Blorp")]);
        for (word, model) in [
            ("Zorbhaus", "Blank"),
            ("Quux", "Blorp"),
            // Not in the list, as when the line was edited and not saved.
            ("Zorbhaus", "Haus"),
        ] {
            assert_eq!(words.forms(word, model, 3, |_| true), (Vec::new(), false));
        }
    }
}
