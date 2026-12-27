#![allow(clippy::pedantic)]
//! The Hunspell engine against dictionaries people actually install.
//!
//! The fixtures in the unit tests are three words long. These are the real
//! thing -- Hspell's Hebrew is 7.8 MB and 469,509 entries, and the Latin pack
//! carries two genuine defects -- and they are what the engine exists for, so
//! the format is exercised at full size rather than in miniature.
//!
//! Skipped when the packs are not installed, so a checkout without them still
//! runs the suite. `LANG_CHECK_TEST_PACKS` names the directory to look in;
//! otherwise the usual system locations are searched.

use lang_check::checker::Diagnostic;
use lang_check::engines::Engine;
use lang_check::engines::hunspell::HunspellEngine;
use lang_check::packs::PackRegistry;

fn registry() -> PackRegistry {
    std::env::var("LANG_CHECK_TEST_PACKS").map_or_else(
        |_| PackRegistry::new(),
        |dir| PackRegistry::new().with_search_paths([dir]),
    )
}

/// The engine, or `None` when this machine has no pack for `language`.
fn engine_for(language: &str) -> Option<HunspellEngine> {
    let registry = registry();
    if registry.resolve(language).is_err() {
        eprintln!("skipping: no {language} pack installed");
        return None;
    }
    Some(HunspellEngine::new(registry, Vec::new()))
}

/// The words a check reported, recovered from their byte spans.
async fn misspelt(engine: &mut HunspellEngine, text: &str, language: &str) -> Vec<String> {
    let found: Vec<Diagnostic> = engine.check(text, language).await.expect("check");
    found
        .iter()
        .map(|d| text[d.start_byte as usize..d.end_byte as usize].to_string())
        .collect()
}

#[tokio::test]
async fn hebrew_accepts_real_words_and_flags_typos() {
    let Some(mut engine) = engine_for("he") else {
        return;
    };
    // "This is text in Hebrew" with two deliberate doublings.
    let clean = "\u{5d6}\u{5d4}\u{5d5} \u{5d8}\u{5e7}\u{5e1}\u{5d8} \u{5d1}\u{5e2}\u{5d1}\u{5e8}\u{5d9}\u{5ea}";
    assert!(
        misspelt(&mut engine, clean, "he").await.is_empty(),
        "real Hebrew was reported as misspelt"
    );

    let typos = "\u{5d6}\u{5d4}\u{5d5}\u{5d5} \u{5d8}\u{5e7}\u{5e1}\u{5d8}\u{5d8}";
    let found = misspelt(&mut engine, typos, "he").await;
    assert_eq!(found.len(), 2, "{found:?}");
}

#[tokio::test]
async fn hebrew_offsets_land_on_the_word() {
    let Some(mut engine) = engine_for("he") else {
        return;
    };
    // Hebrew is right-to-left on screen and in logical order in the buffer,
    // so a span is only correct if it slices back to the word it named.
    let text = "\u{5d6}\u{5d4}\u{5d5} \u{5d8}\u{5e7}\u{5e1}\u{5d8}\u{5d8} \u{5d1}\u{5e2}\u{5d1}\u{5e8}\u{5d9}\u{5ea}";
    let found: Vec<Diagnostic> = engine.check(text, "he").await.unwrap();
    for d in &found {
        let slice = &text[d.start_byte as usize..d.end_byte as usize];
        assert!(
            !slice.is_empty() && !slice.contains(' '),
            "span {}..{} is not one word: {slice:?}",
            d.start_byte,
            d.end_byte
        );
    }
}

#[tokio::test]
async fn latin_accepts_caesar_and_flags_typos() {
    let Some(mut engine) = engine_for("la") else {
        return;
    };
    assert!(
        misspelt(&mut engine, "Gallia est omnis divisa in partes tres", "la")
            .await
            .is_empty(),
        "real Latin was reported as misspelt"
    );
    assert_eq!(
        misspelt(&mut engine, "Galllia diviisa parrtes", "la").await,
        vec!["Galllia", "diviisa", "parrtes"]
    );
}

#[tokio::test]
async fn a_suggestion_is_offered_for_a_near_miss() {
    let Some(mut engine) = engine_for("la") else {
        return;
    };
    let found: Vec<Diagnostic> = engine.check("Galllia", "la").await.unwrap();
    assert_eq!(found.len(), 1);
    assert!(
        found[0].suggestions.iter().any(|s| s == "Gallia"),
        "expected Gallia among {:?}",
        found[0].suggestions
    );
}

#[tokio::test]
async fn a_large_dictionary_loads_once_and_answers_fast() {
    let Some(mut engine) = engine_for("he") else {
        return;
    };
    let text = "\u{5d6}\u{5d4}\u{5d5} \u{5d8}\u{5e7}\u{5e1}\u{5d8}";

    let cold = std::time::Instant::now();
    engine.check(text, "he").await.unwrap();
    let cold = cold.elapsed();

    let warm = std::time::Instant::now();
    for _ in 0..50 {
        engine.check(text, "he").await.unwrap();
    }
    let warm = warm.elapsed() / 50;

    // The point is that the 7.8 MB parse happens once per session. Generous
    // bounds: this asserts the cache exists, not a benchmark figure.
    assert!(
        warm * 10 < cold,
        "warm check ({warm:?}) is not meaningfully faster than the cold one ({cold:?}); \
         the dictionary is being reloaded"
    );
}

/// The user's dictionary with `lines` in its file for German, or `None` without a pack.
fn german_words(lines: &str) -> Option<lang_check::dictionary::Dictionary> {
    let pack = registry().resolve("de").ok().or_else(|| {
        eprintln!("skipping: no de pack installed");
        None
    })?;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
    std::fs::write(dir.path().join(".languagecheck/dictionary.de.txt"), lines).unwrap();
    let mut config = lang_check::config::Config::default();
    // The engine stays off: the pack only says how a model word inflects.
    config.engines.hunspell.dictionary_paths =
        std::iter::once(("de".to_string(), pack.aff.to_string_lossy().into_owned())).collect();
    let (words, problems) = lang_check::dictionary::Dictionary::for_workspace(
        dir.path(),
        &config,
        &config.dictionaries,
    )
    .unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    Some(words)
}

#[test]
fn a_german_word_inflects_like_its_model() {
    // Line, forms that are right, forms that are not.
    let cases = [
        (
            "Zorbtag/Tag",
            "Zorbtage Zorbtagen Zorbtages Zorbtags",
            "Zorbtager Zorbt\u{e4}ge",
        ),
        (
            "Zorbkind/Kind",
            "Zorbkinder Zorbkindern Zorbkindes",
            "Zorbkinde Zorbkinders",
        ),
        ("Zorbfrau/Frau", "Zorbfrauen", "Zorbfraus Zorbfraue"),
        ("Zorbauto/Auto", "Zorbautos", "Zorbautoe Zorbautoen"),
        (
            "Zorbhaus/Haus",
            "Zorbh\u{e4}user Zorbh\u{e4}usern Zorbhauses ZORBHAUS",
            "Zorbhauser Zorbhausen zorbhaus",
        ),
        (
            "Zorbfenster/Fenster",
            "Zorbfenstern Zorbfensters",
            "Zorbfensteren Zorbfensterer",
        ),
        (
            "Zorbfluss/Fluss",
            "Zorbflusses Zorbfl\u{fc}ssen",
            "Zorbflu\u{df} Zorbflussen",
        ),
        (
            "Zorbstra\u{df}e/Stra\u{df}e",
            "Zorbstra\u{df}en ZORBSTRASSE",
            "Zorbstrasse Zorbstra\u{df}es",
        ),
        (
            "zorbig/billig",
            "zorbige zorbigem zorbigere zorbigsten",
            "zorbigs zorbigest",
        ),
        (
            "zorben/leben",
            "zorbe zorbst zorbt zorbte zorbtet zorbend Zorben ZORBEN",
            "zorbet zorbtst",
        ),
        (
            "gezorbt/gelebt",
            "gezorbt gezorbte gezorbten",
            "gezorbst gezorbtest",
        ),
        (
            "zorbfahren/fahren",
            "zorbfahre",
            "zorbf\u{e4}hrt zorbfahrte",
        ),
        (
            "abzorben/ablegen",
            "abzorbe abzorbte",
            // The participle is an entry of its own.
            "abzorbene abgezorbt",
        ),
    ];
    let lines: Vec<_> = cases.iter().map(|(line, ..)| *line).collect();
    let Some(words) = german_words(&lines.join("\n")) else {
        return;
    };
    for (line, right, wrong) in cases {
        for form in right.split(' ') {
            assert!(words.contains(form), "{line}: {form} is right");
        }
        for form in wrong.split(' ') {
            assert!(!words.contains(form), "{line}: {form} is wrong");
        }
    }
}

#[test]
fn a_german_word_forms_compounds_like_its_model() {
    let Some(words) =
        german_words("Zorbhaus/Haus\nZorbfrau/Frau\nZorbfrauen/Frauen\n*Zorbhausdach\n")
    else {
        return;
    };
    for compound in [
        "Zorbhaust\u{fc}r",
        "Glaszorbhaus",
        "Glaszorbhaust\u{fc}r",
        "Zorbfrauenhaus",
    ] {
        assert!(words.contains(compound), "{compound}");
    }
    for other in [
        "Zorbhausqux",
        "Zorbhausdach",
        "Zorbfrauhaus",
        "Haust\u{fc}rchen",
        "Haus",
    ] {
        assert!(!words.contains(other), "{other}");
    }
}
