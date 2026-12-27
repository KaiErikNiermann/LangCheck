use std::collections::HashMap;

use crate::config::Config;

/// Built-in file extension → canonical language ID mappings.
/// These are always available without any configuration.
const BUILTIN_EXTENSIONS: &[(&str, &str)] = &[
    ("md", "markdown"),
    ("markdown", "markdown"),
    ("html", "html"),
    ("htm", "html"),
    ("xhtml", "html"),
    ("tex", "latex"),
    ("latex", "latex"),
    ("ltx", "latex"),
    ("tree", "forester"),
    ("tiny", "tinylang"),
    ("rst", "rst"),
    ("rest", "rst"),
    ("Rnw", "sweave"),
    ("rnw", "sweave"),
    ("bib", "bibtex"),
    ("org", "org"),
    ("typ", "typst"),
];

/// Language ID aliases: an editor may send these as `language_id`,
/// and we resolve them to a canonical ID that has a tree-sitter grammar
/// and prose extractor. VS Code and the language server protocol say
/// `restructuredtext`; the TeX and `rnoweb` names are Neovim's filetypes.
const LANGUAGE_ID_ALIASES: &[(&str, &str)] = &[
    ("mdx", "markdown"),
    ("xhtml", "html"),
    ("restructuredtext", "rst"),
    ("tex", "latex"),
    ("plaintex", "latex"),
    ("bib", "bibtex"),
    ("rnoweb", "sweave"),
];

/// The set of canonical language IDs with built-in tree-sitter support.
pub const SUPPORTED_LANGUAGE_IDS: &[&str] = &[
    "markdown", "html", "latex", "forester", "tinylang", "rst", "sweave", "bibtex", "org", "typst",
];

/// Look up the built-in canonical language ID for a file extension.
#[must_use]
pub fn builtin_language_for_extension(ext: &str) -> Option<&'static str> {
    BUILTIN_EXTENSIONS
        .iter()
        .find_map(|&(builtin_ext, lang_id)| {
            builtin_ext.eq_ignore_ascii_case(ext).then_some(lang_id)
        })
}

/// Detect the canonical language ID for a file path based on its extension.
///
/// Checks user-defined aliases from config first, then built-in mappings.
/// Returns `"markdown"` as the default when no match is found.
#[must_use]
pub fn detect_language(path: &std::path::Path, config: &Config) -> String {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return "markdown".to_string();
    };

    // User-defined aliases take priority
    if let Some(lang_id) = configured_language(ext, config) {
        return lang_id.to_string();
    }

    // Built-in mappings
    if let Some(lang_id) = builtin_language_for_extension(ext) {
        return lang_id.to_string();
    }

    "markdown".to_string()
}

/// Whether a grammar reads files with this path's extension.
#[must_use]
pub fn has_grammar(path: &std::path::Path, config: &Config) -> bool {
    let extension = path.extension().and_then(|e| e.to_str());
    extension.is_some_and(|ext| {
        configured_language(ext, config).is_some() || builtin_language_for_extension(ext).is_some()
    })
}

/// Every extension `languages.extensions` lists, lowercase and without a leading dot,
/// with the canonical language it is mapped to.
pub fn configured_extensions(config: &Config) -> impl Iterator<Item = (String, &str)> {
    config
        .languages
        .extensions
        .iter()
        .flat_map(|(lang_id, extensions)| {
            extensions.iter().map(|ext| {
                let ext = ext.trim_start_matches('.').to_lowercase();
                (ext, resolve_language_id(lang_id))
            })
        })
}

fn configured_language<'a>(ext: &str, config: &'a Config) -> Option<&'a str> {
    configured_extensions(config)
        .find(|(listed, _)| listed.eq_ignore_ascii_case(ext))
        .map(|(_, lang_id)| lang_id)
}

/// The canonical language of a document an editor calls `lang_id`.
///
/// What the config says of the file's extension wins, as it does on the command line:
/// an editor has its own name for the format, or none.
#[must_use]
pub fn document_language<'a>(
    lang_id: &'a str,
    path: Option<&std::path::Path>,
    config: &'a Config,
) -> &'a str {
    path.and_then(|path| path.extension()?.to_str())
        .and_then(|ext| configured_language(ext, config))
        .unwrap_or_else(|| resolve_language_id(lang_id))
}

/// Resolve a language ID to its canonical form.
///
/// Handles aliases like `"mdx"` → `"markdown"`, `"xhtml"` → `"html"`.
/// Returns the input unchanged if it's already canonical or unknown.
#[must_use]
pub fn resolve_language_id(lang_id: &str) -> &str {
    for &(alias, canonical) in LANGUAGE_ID_ALIASES {
        if alias.eq_ignore_ascii_case(lang_id) {
            return canonical;
        }
    }
    lang_id
}

/// Get all file extensions (without leading dots) for a given canonical language ID.
///
/// Combines built-in extensions with any user-defined aliases from config.
#[must_use]
pub fn extensions_for_language(lang_id: &str, config: &Config) -> Vec<String> {
    let mut exts: Vec<String> = BUILTIN_EXTENSIONS
        .iter()
        .filter(|&&(_, lid)| lid == lang_id)
        .map(|&(ext, _)| ext.to_string())
        .collect();

    for (ext, listed_for) in configured_extensions(config) {
        if listed_for == lang_id && !exts.contains(&ext) {
            exts.push(ext);
        }
    }

    exts
}

/// Get all `(glob_pattern, canonical_language_id)` pairs for workspace scanning.
///
/// Returns one entry per file extension, e.g. `("**/*.md", "markdown")`.
#[must_use]
pub fn all_file_patterns(config: &Config) -> Vec<(String, String)> {
    let mut seen: HashMap<String, String> = HashMap::new();

    // User-defined patterns, which win here as in `detect_language`
    for (ext, lang_id) in configured_extensions(config) {
        seen.entry(ext).or_insert_with(|| lang_id.to_string());
    }

    // Built-in patterns
    for &(ext, lang_id) in BUILTIN_EXTENSIONS {
        seen.entry(ext.to_string())
            .or_insert_with(|| lang_id.to_string());
    }

    seen.into_iter()
        .map(|(ext, lang)| (format!("**/*.{ext}"), lang))
        .collect()
}

/// Resolve a canonical language ID to its tree-sitter [`Language`](tree_sitter::Language).
///
/// Falls back to Markdown for unknown language IDs.
#[must_use]
pub fn resolve_ts_language(lang: &str) -> tree_sitter::Language {
    match lang {
        "html" => tree_sitter_html::LANGUAGE.into(),
        "latex" | "sweave" => codebook_tree_sitter_latex::LANGUAGE.into(),
        "forester" => crate::grammars::FORESTER.into(),
        "tinylang" => crate::grammars::TINYLANG.into(),
        "rst" => tree_sitter_rst::LANGUAGE.into(),
        "bibtex" => crate::grammars::BIBTEX.into(),
        "org" => crate::grammars::ORG.into(),
        "typst" => crate::grammars::TYPST.into(),
        _ => tree_sitter_md::LANGUAGE.into(),
    }
}

/// Primary subtags that `LanguageTool` accepts but cannot spell-check without
/// a region, paired with the variant to assume when the document names none.
///
/// Measured against `LanguageTool` 6.7: `en` and `de` return zero matches for
/// text full of misspellings, while their variants return them all. `fr`, `pt`
/// and `nl` spell-check bare and are deliberately absent, so a document that
/// says `fr` is checked as `fr` and not silently promoted to `fr-FR`.
const AMBIGUOUS_SPELL_LANGUAGES: &[(&str, &str)] = &[("en", "en-US"), ("de", "de-DE")];

/// Resolve a language a document declared into a tag the engines can use.
///
/// Typst writes `#set text(lang: "en")` for hyphenation and quotation marks,
/// where a region is optional and usually left out, and `lang-check-begin
/// lang:en` is written the same way. Passed through as-is, `LanguageTool`
/// reports nothing at all for such a region — the language is accepted and
/// every misspelling in it is missed.
///
/// `default_language` supplies the region when it agrees on the language, so a
/// document set to `en-GB` keeps British spelling in a section that only says
/// `en`. The default is resolved the same way first: `spell_language: en` is
/// as region-less as `lang: "en"`, and a document that declares nothing is
/// checked in it (#92).
#[must_use]
pub fn resolve_spell_language(declared: &str, default_language: &str) -> String {
    if declared.contains('-') {
        return declared.to_string();
    }
    let default_language = with_spell_variant(default_language);
    if primary_subtag(default_language).eq_ignore_ascii_case(declared) {
        return default_language.to_string();
    }
    with_spell_variant(declared).to_string()
}

/// The language of a tag, without its region or script: `de` of `de-AT` and of
/// `de_AT`, the way Hunspell writes it. In the case the tag has.
#[must_use]
pub fn primary_subtag(tag: &str) -> &str {
    tag.split(['-', '_']).next().unwrap_or(tag)
}

/// The configured `spell_language` as the engines receive it.
#[must_use]
pub fn resolve_default_spell_language(default_language: &str) -> String {
    resolve_spell_language(default_language, default_language)
}

/// `tag`, or the variant from [`AMBIGUOUS_SPELL_LANGUAGES`] when `tag` is a
/// bare primary subtag that cannot be spell-checked on its own.
fn with_spell_variant(tag: &str) -> &str {
    AMBIGUOUS_SPELL_LANGUAGES
        .iter()
        .find(|(primary, _)| primary.eq_ignore_ascii_case(tag))
        .map_or(tag, |(_, variant)| variant)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn default_config() -> Config {
        Config::default()
    }

    #[test]
    fn detect_builtin_markdown() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("README.md"), &config), "markdown");
    }

    #[test]
    fn builtin_language_for_extension_matches_case_insensitively() {
        assert_eq!(builtin_language_for_extension("HTML"), Some("html"));
        assert_eq!(builtin_language_for_extension("unknown"), None);
    }

    #[test]
    fn detect_builtin_html_variants() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("page.html"), &config), "html");
        assert_eq!(detect_language(Path::new("page.htm"), &config), "html");
    }

    #[test]
    fn detect_builtin_latex_variants() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("paper.tex"), &config), "latex");
        assert_eq!(detect_language(Path::new("paper.latex"), &config), "latex");
        assert_eq!(detect_language(Path::new("paper.ltx"), &config), "latex");
    }

    #[test]
    fn detect_builtin_forester() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("doc.tree"), &config), "forester");
    }

    #[test]
    fn detect_unknown_defaults_to_markdown() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("notes.txt"), &config), "markdown");
        assert_eq!(detect_language(Path::new("no_ext"), &config), "markdown");
    }

    #[test]
    fn detect_user_alias() {
        let mut config = default_config();
        config
            .languages
            .extensions
            .insert("markdown".to_string(), vec!["mdx".to_string()]);
        assert_eq!(detect_language(Path::new("page.mdx"), &config), "markdown");
    }

    #[test]
    fn an_editors_document_is_read_as_the_config_says() {
        let config: Config =
            serde_yaml::from_str("languages: {extensions: {mdx: [.NOTE, md], typst: [txt]}}")
                .unwrap();
        for (lang_id, file, language) in [
            ("plaintext", Some("a.txt"), "typst"),
            ("plaintext", Some("a.note"), "markdown"),
            ("restructuredtext", Some("a.rst"), "rst"),
            ("plaintext", Some("a.log"), "plaintext"),
            ("latex", None, "latex"),
        ] {
            let path = file.map(Path::new);
            assert_eq!(
                document_language(lang_id, path, &config),
                language,
                "{file:?}"
            );
        }
    }

    #[test]
    fn the_walk_reads_a_file_as_its_check_does() {
        let config: Config =
            serde_yaml::from_str("languages: {extensions: {latex: [.md]}}").unwrap();
        let patterns = all_file_patterns(&config);
        assert_eq!(detect_language(Path::new("a.md"), &config), "latex");
        assert!(
            patterns.contains(&("**/*.md".into(), "latex".into())),
            "{patterns:?}"
        );
    }

    #[test]
    fn user_alias_takes_priority() {
        let mut config = default_config();
        // Map .md to html (weird but tests priority)
        config
            .languages
            .extensions
            .insert("html".to_string(), vec!["md".to_string()]);
        assert_eq!(detect_language(Path::new("README.md"), &config), "html");
    }

    #[test]
    fn resolve_known_alias() {
        assert_eq!(resolve_language_id("mdx"), "markdown");
        assert_eq!(resolve_language_id("xhtml"), "html");
    }

    #[test]
    fn resolve_canonical_unchanged() {
        assert_eq!(resolve_language_id("markdown"), "markdown");
        assert_eq!(resolve_language_id("html"), "html");
        assert_eq!(resolve_language_id("latex"), "latex");
        assert_eq!(resolve_language_id("forester"), "forester");
    }

    #[test]
    fn resolve_unknown_unchanged() {
        assert_eq!(resolve_language_id("python"), "python");
    }

    #[test]
    fn extensions_for_markdown() {
        let config = default_config();
        let exts = extensions_for_language("markdown", &config);
        assert!(exts.contains(&"md".to_string()));
        assert!(exts.contains(&"markdown".to_string()));
    }

    #[test]
    fn extensions_with_user_additions() {
        let mut config = default_config();
        config
            .languages
            .extensions
            .insert("markdown".to_string(), vec!["mdx".to_string()]);
        let exts = extensions_for_language("markdown", &config);
        assert!(exts.contains(&"md".to_string()));
        assert!(exts.contains(&"mdx".to_string()));
    }

    #[test]
    fn all_file_patterns_includes_builtins() {
        let config = default_config();
        let patterns = all_file_patterns(&config);
        assert!(
            patterns
                .iter()
                .any(|(p, l)| p == "**/*.md" && l == "markdown")
        );
        assert!(
            patterns
                .iter()
                .any(|(p, l)| p == "**/*.html" && l == "html")
        );
        assert!(
            patterns
                .iter()
                .any(|(p, l)| p == "**/*.tex" && l == "latex")
        );
        assert!(
            patterns
                .iter()
                .any(|(p, l)| p == "**/*.tree" && l == "forester")
        );
    }

    #[test]
    fn all_file_patterns_includes_user_aliases() {
        let mut config = default_config();
        config
            .languages
            .extensions
            .insert("markdown".to_string(), vec!["mdx".to_string()]);
        let patterns = all_file_patterns(&config);
        assert!(
            patterns
                .iter()
                .any(|(p, l)| p == "**/*.mdx" && l == "markdown")
        );
    }

    #[test]
    fn case_insensitive_extension_detection() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("page.HTML"), &config), "html");
        assert_eq!(detect_language(Path::new("paper.TEX"), &config), "latex");
    }

    #[test]
    fn language_config_from_yaml() {
        let yaml = r#"
languages:
  extensions:
    markdown:
      - mdx
      - Rmd
    latex:
      - sty
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(detect_language(Path::new("page.mdx"), &config), "markdown");
        assert_eq!(
            detect_language(Path::new("analysis.Rmd"), &config),
            "markdown"
        );
        assert_eq!(detect_language(Path::new("style.sty"), &config), "latex");
    }

    #[test]
    fn detect_builtin_sweave() {
        let config = default_config();
        assert_eq!(
            detect_language(Path::new("analysis.Rnw"), &config),
            "sweave"
        );
        assert_eq!(
            detect_language(Path::new("analysis.rnw"), &config),
            "sweave"
        );
    }

    #[test]
    fn resolve_sweave_unchanged() {
        // sweave is its own canonical ID, not an alias
        assert_eq!(resolve_language_id("sweave"), "sweave");
    }

    #[test]
    fn sweave_in_supported_language_ids() {
        assert!(
            SUPPORTED_LANGUAGE_IDS.contains(&"sweave"),
            "sweave should be in SUPPORTED_LANGUAGE_IDS"
        );
    }

    #[test]
    fn detect_builtin_bibtex() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("refs.bib"), &config), "bibtex");
    }

    #[test]
    fn bibtex_in_supported_language_ids() {
        assert!(
            SUPPORTED_LANGUAGE_IDS.contains(&"bibtex"),
            "bibtex should be in SUPPORTED_LANGUAGE_IDS"
        );
    }

    #[test]
    fn detect_builtin_org() {
        let config = default_config();
        assert_eq!(detect_language(Path::new("notes.org"), &config), "org");
    }

    #[test]
    fn org_in_supported_language_ids() {
        assert!(
            SUPPORTED_LANGUAGE_IDS.contains(&"org"),
            "org should be in SUPPORTED_LANGUAGE_IDS"
        );
    }

    #[test]
    fn a_tag_with_a_region_is_left_alone() {
        assert_eq!(resolve_spell_language("en-GB", "fr"), "en-GB");
        assert_eq!(resolve_spell_language("de-CH", "en-US"), "de-CH");
    }

    #[test]
    fn a_bare_tag_takes_the_region_the_document_already_uses() {
        assert_eq!(resolve_spell_language("en", "en-GB"), "en-GB");
        assert_eq!(resolve_spell_language("de", "de-AT"), "de-AT");
    }

    #[test]
    fn a_bare_ambiguous_tag_gets_a_variant_languagetool_can_spell_check() {
        // Bare "en" and "de" report nothing at all from LanguageTool 6.7.
        assert_eq!(resolve_spell_language("en", "fr"), "en-US");
        assert_eq!(resolve_spell_language("de", "fr"), "de-DE");
    }

    #[test]
    fn a_bare_unambiguous_tag_stays_bare() {
        assert_eq!(resolve_spell_language("fr", "en-US"), "fr");
        assert_eq!(resolve_spell_language("nl", "en-US"), "nl");
    }

    #[test]
    fn a_bare_ambiguous_default_gets_a_variant_too() {
        // `spell_language: en` with nothing declared (#92).
        assert_eq!(resolve_spell_language("en", "en"), "en-US");
        assert_eq!(resolve_spell_language("DE", "de"), "de-DE");
        assert_eq!(resolve_spell_language("en-GB", "en"), "en-GB");
        assert_eq!(resolve_spell_language("fr", "fr"), "fr");
    }

    #[test]
    fn the_primary_subtag_is_the_same_however_the_tag_is_written() {
        for tag in ["de", "de-AT", "de_AT", "de-Latn-AT"] {
            assert_eq!(primary_subtag(tag), "de", "{tag}");
        }
        assert_eq!(primary_subtag(""), "");
    }
}
