//! What the documentation says about the config file, held to the config schema.
//!
//! The command line has its own tests, in `src/bin/language-check.rs`.

#[path = "../src/bin/support/pages.rs"]
mod pages;

use lang_check::config::Config;
use pages::{code_blocks, english_pages};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const REFERENCE: &str = "docs/reference/config-schema.md";

/// The page's section about each table of the schema.
const SECTIONS: &[(&str, &str)] = &[
    ("Config", "Top-Level Fields"),
    ("EngineConfig", "Engines"),
    ("HarperConfig", "HarperConfig"),
    ("LanguageToolConfig", "LanguageToolConfig"),
    ("ValeConfig", "ValeConfig"),
    ("ProselintConfig", "ProselintConfig"),
    ("HunspellConfig", "HunspellConfig"),
    ("ExternalProvider", "External Providers"),
    ("WasmPlugin", "WASM Plugins"),
    ("RuleConfig", "Rule Config"),
    ("AutoFixRule", "Auto-Fix"),
    ("PerformanceConfig", "Performance"),
    ("LanguageConfig", "Languages"),
    ("LaTeXConfig", "`languages.latex`"),
    ("TypstConfig", "Typst"),
    ("DictionaryConfig", "Dictionaries"),
    ("MorphologyConfig", "Morphology"),
    ("IdentifierConfig", "Identifiers"),
    ("NameConfig", "Names"),
    ("WorkspaceConfig", "Workspace"),
];

/// Keys that mark a YAML block as some other file: a schema for a language, a
/// workflow, a rule file of another checker.
const OTHER_FILES: &[&str] = &["prose_patterns", "jobs", "on", "steps", "extends"];

/// The schema's tables by name, each with its properties.
fn tables() -> BTreeMap<String, Value> {
    let schema = Config::json_schema();
    let mut tables: BTreeMap<String, Value> = schema["definitions"]
        .as_object()
        .expect("definitions")
        .iter()
        .filter_map(|(name, table)| Some((name.clone(), table.get("properties")?.clone())))
        .collect();
    tables.insert("Config".to_string(), schema["properties"].clone());
    tables
}

/// The text under `heading`, up to the next heading of any level.
fn section<'a>(page: &'a str, heading: &str) -> Option<&'a str> {
    let start = page.split_inclusive('\n').scan(0, |at, line| {
        let begin = *at;
        *at += line.len();
        Some((begin + line.len(), line))
    });
    let (from, _) = start.into_iter().find(|(_, line)| {
        line.starts_with("##") && line.trim_start_matches('#').trim() == heading
    })?;
    let rest = &page[from..];
    Some(&rest[..rest.find("\n#").unwrap_or(rest.len())])
}

/// The cells of a table's row. `\|` is a bar inside one.
fn cells(row: &str) -> Vec<String> {
    let row = row.trim().trim_start_matches('|').trim_end_matches('|');
    row.replace("\\|", "\0")
        .split('|')
        .map(|cell| cell.trim().replace('\0', "|"))
        .collect()
}

/// A default as the page writes it, or `None` for a table of its own.
fn written(default: &Value) -> Option<String> {
    match default {
        Value::Null => Some("unset".to_string()),
        Value::Array(items) if !items.is_empty() => None,
        Value::Object(map) if !map.is_empty() => None,
        plain => Some(format!("`{plain}`")),
    }
}

#[test]
fn every_config_key_has_a_row_with_its_default() {
    let pages = english_pages();
    let Some((_, page)) = pages.iter().find(|(name, _)| name == REFERENCE) else {
        assert!(pages.is_empty(), "{REFERENCE} is missing");
        return;
    };
    let tables = tables();
    let named: BTreeSet<_> = SECTIONS
        .iter()
        .map(|(table, _)| (*table).to_string())
        .collect();
    assert_eq!(
        named,
        tables.keys().cloned().collect(),
        "SECTIONS, and the schema's tables: give a new one a section in {REFERENCE}"
    );

    let mut wrong = Vec::new();
    for (table, heading) in SECTIONS {
        let Some(section) = section(page, heading) else {
            wrong.push(format!("no section `{heading}`, for {table}"));
            continue;
        };
        let mut lines = section
            .lines()
            .skip_while(|line| !line.starts_with('|'))
            .take_while(|line| line.starts_with('|'));
        let columns = lines.next().map(cells).unwrap_or_default();
        let default_column = columns.iter().position(|column| *column == "Default");
        let rows: BTreeMap<String, Vec<String>> = lines
            .filter_map(|line| {
                let cells = cells(line);
                Some((
                    cells[0].strip_prefix('`')?.strip_suffix('`')?.to_string(),
                    cells,
                ))
            })
            .collect();
        let keys = tables[*table].as_object().expect("properties");
        for (key, property) in keys {
            if property.get("deprecated") == Some(&Value::Bool(true)) {
                continue;
            }
            let Some(row) = rows.get(key.as_str()) else {
                wrong.push(format!("`{heading}` has no row for `{key}`"));
                continue;
            };
            let Some(column) = default_column else {
                continue;
            };
            let default = property.get("default").unwrap_or(&Value::Null);
            // The schema gives a table without its empty lists and maps, and
            // `exclude` without the built-in list: see `make_completions_safe`.
            let is_table = property.get("allOf").is_some() && default.is_object();
            let plain = written(default).filter(|_| !is_table && key != "exclude");
            let expected = match (table, key.as_str(), plain) {
                // An engine's table says more; its row in `Engines` says whether it is on.
                (&"EngineConfig", _, None) => format!("`{}`", default["enabled"]),
                (_, _, Some(plain)) => plain,
                (_, _, None) => "See below".to_string(),
            };
            if row[column] != expected {
                let cell = &row[column];
                wrong.push(format!(
                    "`{heading}`, `{key}`: the default is {expected}, not {cell}"
                ));
            }
        }
        for row in rows.keys().filter(|row| !keys.contains_key(*row)) {
            wrong.push(format!(
                "`{heading}` has a row for `{row}`, which is no key"
            ));
        }
    }
    for pattern in Config::default().exclude {
        if !page.contains(&format!("\"{pattern}\"")) {
            wrong.push(format!("the default `exclude` has {pattern:?}"));
        }
    }
    assert!(wrong.is_empty(), "{REFERENCE}:\n{}", wrong.join("\n"));
}

#[test]
fn every_config_example_is_one_the_schema_takes() {
    let validator = jsonschema::draft7::new(&Config::json_schema()).expect("schema compiles");
    let mut wrong = Vec::new();
    let mut checked = 0;
    for (name, text) in english_pages() {
        for (line, block) in code_blocks(&text, &["yaml", "yml"]) {
            let value: Value = match serde_yaml::from_str(&block) {
                Ok(value) => value,
                Err(error) => {
                    wrong.push(format!("{name}:{line}: {error}"));
                    continue;
                }
            };
            if value.is_null() || OTHER_FILES.iter().any(|key| value.get(key).is_some()) {
                continue;
            }
            checked += 1;
            wrong.extend(
                validator
                    .iter_errors(&value)
                    .map(|error| format!("{name}:{line}: {error}")),
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(
        checked > 20 || english_pages().is_empty(),
        "only {checked} examples found"
    );
}

#[test]
fn the_languages_page_has_every_format() {
    const PAGE: &str = "docs/guide/languages.md";
    let pages = english_pages();
    let Some((_, page)) = pages.iter().find(|(name, _)| name == PAGE) else {
        assert!(pages.is_empty(), "{PAGE} is missing");
        return;
    };
    let missing: Vec<_> = lang_check::languages::SUPPORTED_LANGUAGE_IDS
        .iter()
        // The example of the guide to adding one.
        .filter(|id| **id != "tinylang")
        .filter(|id| !page.contains(&format!("| `{id}` ")))
        .collect();
    assert!(missing.is_empty(), "{PAGE} has no row for {missing:?}");
}
