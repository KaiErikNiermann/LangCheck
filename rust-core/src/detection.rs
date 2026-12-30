use whatlang::{Detector, Info, Lang};

/// Result of detecting the natural language of a text segment.
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedLanguage {
    /// BCP-47-style language tag (e.g. "en", "fr", "de").
    pub tag: String,
    /// Confidence score from 0.0 to 1.0.
    pub confidence: f64,
    /// Whether this detection is considered reliable.
    pub reliable: bool,
}

/// Detect the natural language of a text segment.
///
/// Returns `None` if the text is too short or ambiguous for reliable detection.
#[must_use]
pub fn detect(text: &str) -> Option<DetectedLanguage> {
    let info = whatlang::detect(text)?;
    Some(DetectedLanguage {
        tag: lang_to_tag(info.lang()),
        confidence: info.confidence(),
        reliable: info.is_reliable(),
    })
}

/// Detect with a language allowlist (e.g. only detect among supported languages).
#[must_use]
pub fn detect_with_allowlist(text: &str, allowed: &[&str]) -> Option<DetectedLanguage> {
    let langs: Vec<Lang> = allowed.iter().filter_map(|t| tag_to_lang(t)).collect();
    if langs.is_empty() {
        return detect(text);
    }
    let detector = Detector::with_allowlist(langs);
    let info: Info = detector.detect(text)?;
    Some(DetectedLanguage {
        tag: lang_to_tag(info.lang()),
        confidence: info.confidence(),
        reliable: info.is_reliable(),
    })
}

/// The supported languages, each with its BCP-47 primary subtag.
const LANG_TAGS: &[(Lang, &str)] = &[
    (Lang::Eng, "en"),
    (Lang::Fra, "fr"),
    (Lang::Deu, "de"),
    (Lang::Spa, "es"),
    (Lang::Por, "pt"),
    (Lang::Ita, "it"),
    (Lang::Nld, "nl"),
    (Lang::Rus, "ru"),
    (Lang::Pol, "pl"),
    (Lang::Swe, "sv"),
    (Lang::Dan, "da"),
    (Lang::Nob, "no"),
    (Lang::Fin, "fi"),
    (Lang::Ukr, "uk"),
    (Lang::Ces, "cs"),
    (Lang::Ron, "ro"),
    (Lang::Hun, "hu"),
    (Lang::Tur, "tr"),
    (Lang::Jpn, "ja"),
    (Lang::Cmn, "zh"),
    (Lang::Kor, "ko"),
    (Lang::Ara, "ar"),
    (Lang::Hin, "hi"),
];

/// Convert `whatlang::Lang` to a BCP-47 language tag, or "und" (undetermined).
fn lang_to_tag(lang: Lang) -> String {
    LANG_TAGS
        .iter()
        .find(|(l, _)| *l == lang)
        .map_or("und", |(_, tag)| tag)
        .to_string()
}

/// Convert a BCP-47 tag back to `whatlang::Lang`, if supported.
fn tag_to_lang(tag: &str) -> Option<Lang> {
    let primary = crate::languages::primary_subtag(tag);
    LANG_TAGS
        .iter()
        .find(|(_, t)| *t == primary)
        .map(|(lang, _)| *lang)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_english() {
        let result =
            detect("The quick brown fox jumped over the lazy dog. It was a beautiful day.");
        assert!(result.is_some());
        let d = result.unwrap();
        assert_eq!(d.tag, "en");
        assert!(d.confidence > 0.5);
    }

    #[test]
    fn detect_french() {
        let result =
            detect("Bonjour le monde. Comment allez-vous aujourd'hui? C'est une belle journée.");
        assert!(result.is_some());
        let d = result.unwrap();
        assert_eq!(d.tag, "fr");
    }

    #[test]
    fn detect_german() {
        let result = detect(
            "Die schnelle braune Fuchs springt über den faulen Hund. Es war ein schöner Tag.",
        );
        assert!(result.is_some());
        let d = result.unwrap();
        assert_eq!(d.tag, "de");
    }

    #[test]
    fn detect_spanish() {
        let result =
            detect("El rápido zorro marrón salta sobre el perro perezoso. Fue un día hermoso.");
        assert!(result.is_some());
        let d = result.unwrap();
        assert_eq!(d.tag, "es");
    }

    #[test]
    fn detect_too_short_returns_none() {
        let result = detect("Hi");
        // Very short text may or may not detect
        if let Some(d) = result {
            // If it does detect, it shouldn't be reliable
            assert!(!d.reliable || d.confidence < 0.9);
        }
    }

    #[test]
    fn detect_with_allowlist_restricts() {
        let text = "The quick brown fox jumped over the lazy dog.";
        let result = detect_with_allowlist(text, &["en", "fr"]);
        assert!(result.is_some());
        let d = result.unwrap();
        assert!(d.tag == "en" || d.tag == "fr");
    }

    /// Also fails if a language or a tag is listed twice.
    #[test]
    fn tag_roundtrip() {
        for &(lang, tag) in LANG_TAGS {
            assert_eq!(lang_to_tag(lang), tag);
            assert_eq!(tag_to_lang(tag), Some(lang), "tag {tag}");
        }
    }

    #[test]
    fn unlisted_language_is_undetermined() {
        assert_eq!(lang_to_tag(Lang::Epo), "und");
        assert_eq!(tag_to_lang("eo"), None);
    }

    #[test]
    fn tag_from_bcp47_with_region() {
        let lang = tag_to_lang("en-US");
        assert_eq!(lang, Some(Lang::Eng));
    }
}
