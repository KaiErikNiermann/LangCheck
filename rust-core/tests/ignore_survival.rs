#![allow(clippy::pedantic)]
//! How often an ignored finding stays ignored when the text around it changes,
//! and how often the ignore hides something else.
//!
//! The counts are a snapshot: a change to how ignores are matched shows there.

#[path = "common/ignore_eval.rs"]
mod ignore_eval;

use std::collections::BTreeMap;
use std::ops::Range;

use ignore_eval::{Edit, Followed, Policy, SavedOnly, Tally, fingerprint, span};
use lang_check::checker::Diagnostic;
use lang_check::config::Config;
use lang_check::hashing::IgnoreStore;
use lang_check::orchestrator::{CheckContext, Orchestrator};
use lang_check::prose::{ExtractOptions, extract_with_fallback, range_units};

const DOC: &str = include_str!("fixtures/ignore_survival.md");

struct Checker(Orchestrator);

impl Checker {
    fn new() -> Self {
        Self(Orchestrator::new(Config::default()))
    }

    /// The findings of `text`, as the server has them before it applies ignores.
    async fn findings(&mut self, text: &str) -> Vec<Diagnostic> {
        let ranges =
            extract_with_fallback(text, "markdown", None, None, &ExtractOptions::default())
                .unwrap();
        let units = range_units(&ranges, text, "en-US");
        let batch = self
            .0
            .check_units_in(&units, &CheckContext::for_path(None))
            .await
            .unwrap();
        let mut all = Vec::new();
        for (range, mut found) in ranges.iter().zip(batch) {
            range.adopt_diagnostics(text, "markdown", &mut found);
            all.extend(found);
        }
        all
    }
}

/// The words of `text`, as byte ranges.
fn words(text: &str) -> Vec<Range<usize>> {
    let word = regex::Regex::new(r"[\p{L}']+").unwrap();
    word.find_iter(text).map(|m| m.range()).collect()
}

/// The line around `at`: a paragraph or a list item here.
fn line(text: &str, at: usize) -> Range<usize> {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    start..end
}

/// The word before and the word after `target`, on its line.
fn neighbours(text: &str, target: &Range<usize>) -> (Option<Range<usize>>, Option<Range<usize>>) {
    let line = line(text, target.start);
    let words: Vec<_> = words(text)
        .into_iter()
        .filter(|w| w.start >= line.start && w.end <= line.end)
        .collect();
    (
        words.iter().rfind(|w| w.end <= target.start).cloned(),
        words.iter().find(|w| w.start >= target.end).cloned(),
    )
}

/// The edit that accepts the first suggestion of `d`, when that replaces it.
fn fix(d: &Diagnostic) -> Option<(Range<usize>, String)> {
    let suggestion = d.suggestions.first()?;
    (!suggestion.starts_with("Insert ")).then(|| (span(d), suggestion.clone()))
}

/// The edits of each kind tried on `found[i]`.
fn edits(text: &str, found: &[Diagnostic], i: usize) -> Vec<(&'static str, Edit)> {
    let target = span(&found[i]);
    let apart = |r: &Range<usize>| r.end <= target.start || r.start >= target.end;
    let mut out: Vec<(&'static str, Edit)> = Vec::new();

    // SpeedFix: the nearest finding on either side, then every other finding.
    let fixes: Vec<_> = found
        .iter()
        .filter_map(fix)
        .filter(|(r, _)| apart(r))
        .collect();
    let before = fixes.iter().rfind(|(r, _)| r.end <= target.start);
    let after = fixes.iter().find(|(r, _)| r.start >= target.end);
    for one in before.into_iter().chain(after) {
        out.push(("fix the next finding", Edit(vec![one.clone()])));
    }
    let mut all: Vec<(Range<usize>, String)> = Vec::new();
    for one in &fixes {
        if all.last().is_none_or(|(last, _)| last.end <= one.0.start) {
            all.push(one.clone());
        }
    }
    out.push(("fix every other finding", Edit(all)));

    let (previous, next) = neighbours(text, &target);
    for word in previous.iter().chain(&next) {
        out.push((
            "replace the word beside it",
            Edit(vec![(word.clone(), "harbours".into())]),
        ));
        out.push((
            "insert a word two away",
            Edit(vec![if word.end <= target.start {
                (word.start..word.start, "really ".into())
            } else {
                (word.end..word.end, " really".into())
            }]),
        ));
    }
    if let Some(word) = &previous {
        out.push((
            "delete the word beside it",
            Edit(vec![(word.start..target.start, String::new())]),
        ));
        out.push((
            "insert a word beside it",
            Edit(vec![(target.start..target.start, "really ".into())]),
        ));
    }
    if let (Some(a), Some(b)) = (&previous, &next) {
        out.push((
            "replace the words on both sides",
            Edit(vec![
                (a.clone(), "harbours".into()),
                (b.clone(), "boats".into()),
            ]),
        ));
    }
    let paragraph = line(text, target.start);
    out.push((
        "add a sentence to the paragraph",
        Edit(vec![(
            paragraph.end..paragraph.end,
            " It rained all day.".into(),
        )]),
    ));
    out.push((
        "wrap the paragraph",
        Edit(
            text[paragraph.clone()]
                .match_indices(' ')
                .map(|(at, _)| paragraph.start + at)
                .filter(|&at| at > paragraph.start + 1 && apart(&(at..at + 1)))
                .step_by(4)
                .map(|at| (at..at + 1, "\n".to_string()))
                .collect(),
        ),
    ));

    // From here on, what must still be reported.
    let slip = text[target.clone()].to_string();
    if let Some(next) = &next {
        out.push((
            "write the same again after it",
            Edit(vec![(next.end..next.end, format!(" {slip}"))]),
        ));
    }
    if let Some(previous) = &previous {
        out.push((
            "write the same again before it",
            Edit(vec![(previous.start..previous.start, format!("{slip} "))]),
        ));
    }
    out.push((
        "correct it, write the same elsewhere",
        Edit(vec![
            (target.clone(), "harbours".into()),
            (
                paragraph.end..paragraph.end,
                format!(" Boats {slip} nothing here."),
            ),
        ]),
    ));
    out.push((
        "add letters to it",
        Edit(vec![(target.end..target.end, "es".into())]),
    ));
    // Every other word of the line is another word: this is not the sentence it was.
    out.push((
        "rewrite the line around it",
        Edit(
            words(text)
                .into_iter()
                .filter(|w| w.start >= paragraph.start && w.end <= paragraph.end && apart(w))
                .map(|w| (w, "boats".to_string()))
                .collect(),
        ),
    ));
    out
}

async fn measure(policy: fn() -> Box<dyn Policy>) -> BTreeMap<&'static str, Tally> {
    let mut checker = Checker::new();
    let found = checker.findings(DOC).await;
    let mut tallies = BTreeMap::new();
    for i in 0..found.len() {
        for (kind, edit) in edits(DOC, &found, i) {
            let mut policy = policy();
            let mut store = IgnoreStore::new();
            policy.hidden(DOC, &found, &mut store);
            store.ignore(&fingerprint(DOC, &found[i]));
            let after = edit.apply(DOC);
            let found_after = checker.findings(&after).await;
            let hidden = policy.hidden(&after, &found_after, &mut store);
            tallies.entry(kind).or_insert_with(Tally::default).add(
                &found_after,
                &hidden,
                edit.map(&span(&found[i])).as_ref(),
                &found[i].message,
            );
        }
    }
    tallies
}

#[tokio::test]
async fn what_is_saved_alone() {
    insta::assert_yaml_snapshot!(measure(|| Box::new(SavedOnly)).await);
}

#[tokio::test]
async fn followed_over_the_edit() {
    insta::assert_yaml_snapshot!(measure(|| Box::new(Followed::default())).await);
}

/// Edits one after the other, each checked, none of them to the ignored finding:
/// how many findings are still hidden after the last.
#[tokio::test]
async fn a_long_session_loses_none() {
    const EDITS: usize = 25;
    let mut checker = Checker::new();
    let found = checker.findings(DOC).await;
    let (mut kept, mut still_there, mut wrong) = (0, 0, 0);
    for i in 0..found.len() {
        let (mut policy, mut store) = (Followed::default(), IgnoreStore::new());
        policy.hidden(DOC, &found, &mut store);
        store.ignore(&fingerprint(DOC, &found[i]));
        let (mut text, mut target) = (DOC.to_string(), span(&found[i]));
        let (mut now, mut hidden) = (Vec::new(), Vec::new());
        for step in 0..EDITS {
            // Spread over the words by a fixed stride, every other one beside the finding.
            let around: Vec<_> = words(&text)
                .into_iter()
                .filter(|w| w.end <= target.start || w.start >= target.end)
                .collect();
            let nearest = around.partition_point(|w| w.end <= target.start);
            let pick = if step % 2 == 0 {
                (nearest + step % 4).saturating_sub(2).min(around.len() - 1)
            } else {
                (step * 37 + i * 11) % around.len()
            };
            let word = around[pick].clone();
            let edit = Edit(vec![match step % 3 {
                0 => (word, format!("boat{}", ["s", "man", "yard"][step % 3])),
                1 => (word.start..word.start, "quiet ".into()),
                _ => (word, "harbour".into()),
            }]);
            target = edit.map(&target).unwrap();
            text = edit.apply(&text);
            now = checker.findings(&text).await;
            hidden = policy.hidden(&text, &now, &mut store);
        }
        let mut tally = Tally::default();
        tally.add(&now, &hidden, Some(&target), &found[i].message);
        kept += tally.kept;
        still_there += tally.still_there;
        wrong += tally.wrongly_hidden;
    }
    assert!(still_there > 20, "too few to say anything: {still_there}");
    assert_eq!((kept, wrong), (still_there, 0));
}
