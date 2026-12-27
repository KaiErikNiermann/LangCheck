//! What each `include` pattern selects, for the filter of the unknown-words panel.
//!
//! The panel reads patterns itself, in `extension/src/config/filePatterns.ts`,
//! and its test holds it to this table. After a change of what a pattern means,
//! write it anew with `LANGCHECK_UPDATE_PATTERNS=1 cargo test --test pattern_matches`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use lang_check::path_filter::{List, single_pattern};
use serde::Deserialize;

const TABLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/pattern_matches.json"
);

const FILES: [&str; 22] = [
    "README.md",
    "main.typ",
    "docs.typ",
    "docs/a.typ",
    "docs/b.md",
    "docs/.draft.typ",
    "docs/docs/a.typ",
    "docs/deep/er/c.typ",
    "notes/deep/b.md",
    "with space/a.typ",
    "v1.0/a.typ",
    "Größe/ü.md",
    "Größe/日本.md",
    "Größe/😀.md",
    "a*b.md",
    "a[1].md",
    "a{b}.md",
    "a-b.md",
    "a^b.md",
    "a!b.md",
    "a.b+c(d)|e$.md",
    "a,b.md",
];

/// Beside those of the comparison with tsconfig, which has no braces or brackets.
const PATTERNS: &[&str] = &[
    ".",
    "./",
    "**",
    "./**",
    "",
    " ",
    "/docs",
    "..",
    "../a",
    "docs/../a",
    "docs**",
    "a**b.md",
    "***",
    "**/**",
    "**/**/a.typ",
    "docs/**/docs/*",
    "docs\\**\\*.typ",
    "\\docs",
    ".//docs//",
    "docs/**.typ",
    "**.md",
    "**.{md,typ}",
    "docs/**/",
    "*/",
    "*",
    "?",
    "*.*",
    "??????.md",
    "*.{md,typ}",
    "{docs,notes}/**",
    "{docs,notes}",
    "docs/{a,b}.*",
    "{docs/{a,b},main}.*",
    "a{,b}.md",
    "a{*,-}b.md",
    "{docs/**,notes/**}",
    "{**/a,b}.typ",
    "{,docs/}a.typ",
    "{}",
    "{a}",
    "*.{md",
    "*.md}",
    "}",
    "{",
    "a{b,{c}.md",
    "a[*]b.md",
    "a[[]1[]].md",
    "a[{]b[}].md",
    "a[!-]b.md",
    "a[^-]b.md",
    "a[-^!]b.md",
    "a[!!]b.md",
    "a[a-z]b.md",
    "a[ -~]b.md",
    "a[z-a]b.md",
    "a[]b.md",
    "a[!]b.md",
    "a[]-]b.md",
    "a[-",
    "docs/[ab",
    "docs/[a-b].*",
    "docs[/]a.typ",
    "docs[!x]a.typ",
    "docs?a.typ",
    "Gr*",
    "Größe",
    "gröSSe",
    "größe",
    "Gr??e/*",
    "Größe/?.md",
    "Größe/??.md",
    "Größe/[üö].md",
    "Größe/[!a].md",
    "Größe/[à-ÿ].md",
    "a.b+c(d)|e$.md",
    "a?b+c(d)|e$.md",
    "a,b.md",
    "a[,]b.md",
    "with space",
    "with*",
    "v1.0",
    "v1.0/",
    "a.md",
    "docs/a",
    "docs/a.typ/",
    "docs/a.typ/**",
    "DOCS",
];

#[derive(Deserialize)]
struct Compared {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    include: Vec<String>,
}

#[test]
fn the_table_of_what_each_pattern_selects_is_current() {
    let compared: Compared =
        serde_json::from_str(include_str!("fixtures/tsconfig_patterns.json")).unwrap();
    let generated = compared.cases.into_iter().flat_map(|case| case.include);
    let patterns = PATTERNS.iter().map(ToString::to_string).chain(generated);
    // The places in `FILES`, or nothing for a pattern that cannot be read.
    let rows: BTreeMap<String, Option<Vec<usize>>> = patterns
        .map(|pattern| {
            let selected = single_pattern(&pattern, List::Include).map(|glob| {
                let places = 0..FILES.len();
                places.filter(|&i| glob.is_match(FILES[i])).collect()
            });
            (pattern, selected)
        })
        .collect();

    let mut table = format!(
        "{{\"files\": {},\n\"patterns\": {{\n",
        serde_json::to_string(&FILES).unwrap()
    );
    for (index, (pattern, selected)) in rows.iter().enumerate() {
        let (pattern, selected) = (
            serde_json::to_string(pattern).unwrap(),
            serde_json::to_string(selected).unwrap(),
        );
        let comma = if index + 1 < rows.len() { "," } else { "" };
        writeln!(table, "{pattern}: {selected}{comma}").unwrap();
    }
    table.push_str("}}\n");
    if std::env::var_os("LANGCHECK_UPDATE_PATTERNS").is_some() {
        std::fs::write(TABLE, &table).unwrap();
    }
    let kept = std::fs::read_to_string(TABLE).unwrap_or_default();
    assert!(
        kept == table,
        "the table is stale; see the top of this file"
    );
}
