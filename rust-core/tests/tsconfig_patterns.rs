//! `include` and `exclude` select what the same patterns select in a tsconfig.
//!
//! The answers are TypeScript's own, written by
//! `extension/src/test/tsconfigPatterns.test.ts`. Where the core differs on
//! purpose, the difference is listed here with its reason.

use std::collections::BTreeSet;
use std::path::Path;

use lang_check::config::Config;
use lang_check::path_filter::PathFilter;
use serde::Deserialize;

#[derive(Deserialize)]
struct Table {
    files: Vec<String>,
    cases: Vec<Case>,
}

#[derive(Deserialize, Debug)]
struct Case {
    include: Vec<String>,
    exclude: Vec<String>,
    selected: Vec<usize>,
}

impl Case {
    fn segments(&self) -> impl Iterator<Item = &str> {
        let patterns = self.include.iter().chain(&self.exclude);
        patterns.flat_map(|p| p.split('/'))
    }
}

/// Why a case is not compared, or `None` where the core must agree.
fn differs_on_purpose(case: &Case) -> Option<&'static str> {
    let last = |pattern: &String| {
        let segments = pattern.split('/').filter(|s| !s.is_empty());
        segments.last().unwrap_or_default().to_string()
    };
    if case.segments().any(|s| s.starts_with("**") && s != "**") {
        // tsconfig reads it as `*.typ`, one folder.
        return Some("**.typ means every .typ file, at any depth");
    }
    if case
        .include
        .iter()
        .chain(&case.exclude)
        .any(|p| last(p) == "**")
    {
        // tsconfig refuses the pattern.
        return Some("docs/** is everything in docs");
    }
    if case.include.iter().any(|p| last(p) == "v1.0") {
        // To tsconfig, a name with a dot in it is always a file's.
        return Some("a folder can have a dot in its name");
    }
    None
}

/// Whether tsconfig leaves this file out of a wildcard because it is hidden. The
/// core does not: a file is checked or not by the lists alone.
fn is_hidden(file: &str) -> bool {
    file.split('/').any(|s| s.starts_with('.'))
}

#[test]
fn the_core_selects_what_tsconfig_selects() {
    let table: Table =
        serde_json::from_str(include_str!("fixtures/tsconfig_patterns.json")).unwrap();
    let root = Path::new("/ws");
    let mut wrong = Vec::new();
    let mut reasons = BTreeSet::new();
    let (mut compared, mut partial) = (0, 0);
    for case in &table.cases {
        let config = Config {
            include: case.include.clone(),
            exclude: case.exclude.clone(),
            ..Config::default()
        };
        let filter = PathFilter::new(&config, root);
        let picked = |by: &dyn Fn(usize, &str) -> bool| -> Vec<&str> {
            let files = table.files.iter().enumerate();
            files
                .filter(|(i, f)| !is_hidden(f) && by(*i, f))
                .map(|(_, f)| f.as_str())
                .collect()
        };
        let ours = picked(&|_, file| filter.checks(&root.join(file)));
        let theirs = picked(&|index, _| case.selected.contains(&index));
        if let Some(reason) = differs_on_purpose(case) {
            if ours != theirs {
                reasons.insert(reason);
            }
            continue;
        }
        compared += 1;
        partial += usize::from(!ours.is_empty() && ours.len() < picked(&|_, _| true).len());
        if ours != theirs {
            wrong.push(format!(
                "include {:?} exclude {:?}\n  tsconfig {theirs:?}\n  core     {ours:?}",
                case.include, case.exclude
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {compared}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(
        reasons.len(),
        3,
        "a listed difference is no longer one: {reasons:?}"
    );
    // Cases that select nothing or everything on both sides say little.
    assert!(
        partial > 400,
        "only {partial} of {compared} cases select a part"
    );
}
