use std::ops::Range;

use lang_check_str_match::match_str;

use crate::checker::Diagnostic;
use crate::text_util::line_start;

/// Type of ignore directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectiveKind {
    /// Disable checking from this point until a matching Enable.
    Disable,
    /// Re-enable checking (closes the most recent Disable).
    Enable,
    /// Disable checking for the next non-comment line only.
    DisableNextLine,
    /// Begin a scoped region with options (language, type, line count, etc.).
    Begin,
    /// End the most recent scoped Begin region.
    End,
}

/// Options for a `lang-check-begin` directive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BeginOptions {
    /// Only suppress these rule IDs; if empty, suppress all.
    pub rule_ids: Vec<String>,
    /// Override natural language for this region (e.g. "fr", "de").
    pub language: Option<String>,
    /// Re-parse region as this format (e.g. "latex").
    pub doc_type: Option<String>,
    /// Scope applies to a slice of lines after the directive (no end directive needed).
    /// `(start, end)` in 0-indexed line offsets, like Python slice notation `[start:end]`.
    pub line_slice: Option<(usize, usize)>,
    /// Only apply to lines matching this regex pattern.
    pub match_pattern: Option<String>,
    /// Skip lines matching this regex pattern.
    pub exclude_pattern: Option<String>,
    /// Force every prose block in this region to be checked as one continuous
    /// block, overriding the continuation heuristic (e.g. to keep a paragraph
    /// split across `\p{}`/math boundaries from being flagged as separate
    /// sentences). Set by the `block` token on `lang-check-begin`.
    pub block: bool,
}

impl BeginOptions {
    /// Whether the options say how the region's text is read (`lang:`, `type:`, `block`)
    /// and name nothing to suppress in it.
    const fn only_reads(&self) -> bool {
        (self.language.is_some() || self.doc_type.is_some() || self.block)
            && self.rule_ids.is_empty()
            && self.match_pattern.is_none()
            && self.exclude_pattern.is_none()
    }
}

/// A parsed inline ignore directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreDirective {
    /// The byte offset of the line containing this directive.
    pub line_start: usize,
    /// The byte offset of the end of the line containing this directive.
    pub line_end: usize,
    /// What kind of directive this is.
    pub kind: DirectiveKind,
    /// If set, only suppress the specified rule IDs (unified or native).
    /// If empty, suppress all rules. Used by Disable/DisableNextLine.
    pub rule_ids: Vec<String>,
    /// Options for Begin directives; `None` for all other kinds.
    pub options: Option<BeginOptions>,
}

/// A resolved byte range that should be ignored during checking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreRange {
    /// Byte range to ignore.
    pub byte_range: Range<usize>,
    /// If set, only ignore diagnostics matching these rule IDs.
    pub rule_ids: Vec<String>,
}

/// A resolved scoped region from `lang-check-begin` / `lang-check-end`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectiveRegion {
    /// The `lang-check-begin` line itself, when one opened this region.
    pub directive_range: Option<Range<usize>>,
    /// Byte range this region covers.
    pub byte_range: Range<usize>,
    /// Options carried from the `Begin` directive.
    pub options: BeginOptions,
}

/// The full result of resolving all directives: legacy ignore ranges + scoped regions.
#[derive(Debug, Clone, Default)]
pub struct ResolvedDirectives {
    /// Legacy disable/enable and disable-next-line ranges.
    pub ignore_ranges: Vec<IgnoreRange>,
    /// Scoped begin/end regions (may carry language overrides, regex filters, etc.).
    pub regions: Vec<DirectiveRegion>,
}

/// The names a directive can have.
///
/// A name before any that is as near to a misspelling of it (see [`meant`]).
const NAMES: [&str; 5] = [
    "lang-check-disable-next-line",
    "lang-check-disable",
    "lang-check-enable",
    "lang-check-begin",
    "lang-check-end",
];

/// Something in a directive that cannot do what it was written for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectiveProblem {
    /// Where in the document the name or option stands.
    pub byte_range: Range<usize>,
    /// What is wrong with it, as a sentence.
    pub message: String,
}

/// Parses `lang-check-disable` / `lang-check-enable` / `lang-check-disable-next-line`
/// and `lang-check-begin` / `lang-check-end` directives from document text.
pub struct IgnoreParser;

impl IgnoreParser {
    /// Parse all ignore directives from the given text.
    #[must_use]
    pub fn parse_directives(text: &str) -> Vec<IgnoreDirective> {
        let mut directives = Vec::new();

        for (line_start, line) in unfenced_lines(text) {
            let line_end = line_start + line.len();

            if let Some((kind, rule_ids, options)) = Self::extract_directive(line) {
                directives.push(IgnoreDirective {
                    line_start,
                    line_end,
                    kind,
                    rule_ids,
                    options,
                });
            }
        }

        directives
    }

    /// What in the directives of `text` does nothing, or not what it says.
    #[must_use]
    pub fn problems(text: &str) -> Vec<DirectiveProblem> {
        let mut problems = Vec::new();
        for (line_start, line) in unfenced_lines(text) {
            let found = crate::text_util::in_comment(line, |content| {
                let (name, rest) = split_name(content);
                if name == "lang-check-begin" {
                    return Some(option_problems(rest));
                }
                let message = format!(
                    "`{name}` is no directive, so it does nothing. Is `{}` meant?",
                    meant(name)?
                );
                Some(vec![(name.to_string(), message)])
            });
            for (part, message) in found.into_iter().flatten() {
                let start = line_start + line.find(&part).unwrap_or_default();
                problems.push(DirectiveProblem {
                    byte_range: start..start + part.len(),
                    message,
                });
            }
        }
        problems
    }

    /// Resolve parsed directives into concrete byte ranges that should be ignored.
    #[must_use]
    pub fn resolve(text: &str, directives: &[IgnoreDirective]) -> Vec<IgnoreRange> {
        let mut ranges = Vec::new();

        // Track open disable directives (stack for nesting)
        let mut open_disables: Vec<&IgnoreDirective> = Vec::new();

        for directive in directives {
            match &directive.kind {
                DirectiveKind::Disable => {
                    open_disables.push(directive);
                }
                DirectiveKind::Enable => {
                    if let Some(disable) = open_disables.pop() {
                        // The ignored range starts after the disable directive line,
                        // and ends at the start of the enable directive line.
                        let start = next_line_start(text, disable.line_end);
                        ranges.push(IgnoreRange {
                            byte_range: start..directive.line_start,
                            rule_ids: disable.rule_ids.clone(),
                        });
                    }
                }
                DirectiveKind::DisableNextLine => {
                    // Find the next non-empty, non-directive line after this one
                    let start = next_line_start(text, directive.line_end);
                    if start < text.len() {
                        let end = line_end_at(text, start);
                        ranges.push(IgnoreRange {
                            byte_range: start..end,
                            rule_ids: directive.rule_ids.clone(),
                        });
                    }
                }
                // Begin/End are handled by resolve_regions(); skip here.
                DirectiveKind::Begin | DirectiveKind::End => {}
            }
        }

        // Any unclosed disable directives extend to EOF
        for disable in open_disables {
            let start = next_line_start(text, disable.line_end);
            if start < text.len() {
                ranges.push(IgnoreRange {
                    byte_range: start..text.len(),
                    rule_ids: disable.rule_ids.clone(),
                });
            }
        }

        ranges
    }

    /// Check whether a diagnostic should be suppressed by any of the ignore ranges.
    #[must_use]
    pub fn should_ignore(diagnostic: &Diagnostic, ranges: &[IgnoreRange]) -> bool {
        let d_start = diagnostic.start_byte as usize;

        for range in ranges {
            if range.byte_range.contains(&d_start) {
                // If no specific rules, ignore everything
                if range.rule_ids.is_empty() {
                    return true;
                }
                // Check if the diagnostic's rule matches
                if range
                    .rule_ids
                    .iter()
                    .any(|r| r == &diagnostic.unified_id || r == &diagnostic.rule_id)
                {
                    return true;
                }
            }
        }

        false
    }

    /// Parse all directives and resolve to ranges in one step.
    #[must_use]
    pub fn parse(text: &str) -> Vec<IgnoreRange> {
        let directives = Self::parse_directives(text);
        Self::resolve(text, &directives)
    }

    /// Resolve all directives into both legacy ignore ranges and scoped regions.
    #[must_use]
    pub fn resolve_all(text: &str, directives: &[IgnoreDirective]) -> ResolvedDirectives {
        let ignore_ranges = Self::resolve(text, directives);
        let regions = Self::resolve_regions(text, directives);
        ResolvedDirectives {
            ignore_ranges,
            regions,
        }
    }

    /// Resolve `Begin`/`End` directives into `DirectiveRegion` entries.
    /// Byte ranges of `lang-check-begin block` … `lang-check-end` regions,
    /// within which prose blocks are force-merged for continuation checking.
    #[must_use]
    pub fn block_regions(text: &str) -> Vec<Range<usize>> {
        let directives = Self::parse_directives(text);
        Self::resolve_regions(text, &directives)
            .into_iter()
            .filter(|region| region.options.block)
            .map(|region| region.byte_range)
            .collect()
    }

    fn resolve_regions(text: &str, directives: &[IgnoreDirective]) -> Vec<DirectiveRegion> {
        let mut regions = Vec::new();
        let mut open_begins: Vec<&IgnoreDirective> = Vec::new();

        for directive in directives {
            match &directive.kind {
                DirectiveKind::Begin => {
                    let opts = directive.options.clone().unwrap_or_default();

                    if let Some((a, b)) = opts.line_slice {
                        // Auto-closing: scope covers lines a..b after the directive
                        let first_line = next_line_start(text, directive.line_end);
                        let start = advance_n_lines(text, first_line, a);
                        let end = advance_n_lines(text, first_line, b);
                        if start < end {
                            regions.push(DirectiveRegion {
                                directive_range: Some(directive.line_start..directive.line_end),
                                byte_range: start..end,
                                options: opts,
                            });
                        }
                    } else {
                        open_begins.push(directive);
                    }
                }
                DirectiveKind::End => {
                    if let Some(begin) = open_begins.pop() {
                        let opts = begin.options.clone().unwrap_or_default();
                        let start = next_line_start(text, begin.line_end);
                        let end = directive.line_start;
                        if start < end {
                            regions.push(DirectiveRegion {
                                directive_range: Some(begin.line_start..begin.line_end),
                                byte_range: start..end,
                                options: opts,
                            });
                        }
                    }
                }
                _ => {}
            }
        }

        // Unclosed begins extend to EOF
        for begin in open_begins {
            let opts = begin.options.clone().unwrap_or_default();
            let start = next_line_start(text, begin.line_end);
            if start < text.len() {
                regions.push(DirectiveRegion {
                    directive_range: Some(begin.line_start..begin.line_end),
                    byte_range: start..text.len(),
                    options: opts,
                });
            }
        }

        regions
    }

    /// Check whether a diagnostic should be suppressed by any directive region.
    ///
    /// A region that only says how its text is read (see [`BeginOptions::only_reads`])
    /// suppresses nothing.
    #[must_use]
    pub fn should_ignore_by_region(
        diagnostic: &Diagnostic,
        text: &str,
        regions: &[DirectiveRegion],
    ) -> bool {
        let d_start = diagnostic.start_byte as usize;

        for region in regions {
            if !region.byte_range.contains(&d_start) {
                continue;
            }

            if region.options.only_reads() {
                continue;
            }

            // Check match/exclude regex filters
            if !line_matches_filters(text, d_start, &region.options) {
                continue;
            }

            // Rule ID filtering
            if region.options.rule_ids.is_empty() {
                return true;
            }
            if region
                .options
                .rule_ids
                .iter()
                .any(|r| r == &diagnostic.unified_id || r == &diagnostic.rule_id)
            {
                return true;
            }
        }

        false
    }

    /// Extract a directive from a single line of text.
    fn extract_directive(line: &str) -> Option<(DirectiveKind, Vec<String>, Option<BeginOptions>)> {
        crate::text_util::in_comment(line, Self::parse_directive_content)
    }

    /// Parse the content after the comment markers.
    fn parse_directive_content(
        content: &str,
    ) -> Option<(DirectiveKind, Vec<String>, Option<BeginOptions>)> {
        let (name, rest) = split_name(content);
        match name {
            "lang-check-disable-next-line" => {
                Some((DirectiveKind::DisableNextLine, parse_rule_ids(rest), None))
            }
            "lang-check-disable" => Some((DirectiveKind::Disable, parse_rule_ids(rest), None)),
            "lang-check-enable" => Some((DirectiveKind::Enable, Vec::new(), None)),
            "lang-check-begin" => {
                let options = parse_begin_options(rest);
                Some((DirectiveKind::Begin, Vec::new(), Some(options)))
            }
            "lang-check-end" => Some((DirectiveKind::End, Vec::new(), None)),
            _ => None,
        }
    }
}

/// The name of a directive, and what follows it.
fn split_name(content: &str) -> (&str, &str) {
    content
        .split_once(char::is_whitespace)
        .unwrap_or((content, ""))
}

/// The directive that `name`, which is none, was probably meant to be.
///
/// A comment may well begin with another `lang-check-…`, a crate or a file, so only what is
/// two slips or less from a directive counts, or goes on where one of them ends.
fn meant(name: &str) -> Option<&'static str> {
    if !name.starts_with("lang") || NAMES.contains(&name) {
        return None;
    }
    let (slips, nearest) = NAMES
        .map(|known| (strsim::damerau_levenshtein(name, known), known))
        .into_iter()
        .min_by_key(|&(slips, _)| slips)?;
    let goes_on = ["lang-check-disable", "lang-check-enable"]
        .iter()
        .any(|known| name.starts_with(known));
    (slips <= 2 || goes_on).then_some(nearest)
}

/// The options after `lang-check-begin` that do not do what they say, and why.
fn option_problems(mut rest: &str) -> Vec<(String, String)> {
    let mut problems = Vec::new();
    while let Some((option, after)) = next_option(rest) {
        rest = after;
        let problem = match_str!(option {
            "check[{slice}]" => match parse_line_slice(slice) {
                Some((start, end)) if start < end => None,
                Some(_) => Some("covers no line: it ends where it starts, or before".to_string()),
                None => Some(unread_slice()),
            },
            "check[{_}" => Some(unread_slice()),
            "match:{pattern}" | "exclude:{pattern}" => filter_problem(pattern, after),
            _ => None,
        });
        if let Some(problem) = problem {
            problems.push((option.to_string(), format!("`{option}` {problem}.")));
        }
    }
    problems
}

fn unread_slice() -> String {
    "cannot be read, so the directive covers nothing. A slice is two line numbers without \
     spaces, as in `check[:5]` or `check[2:5]`"
        .to_string()
}

/// What is wrong with the `pattern` of a filter that `after` follows.
fn filter_problem(pattern: &str, after: &str) -> Option<String> {
    let unclosed = pattern
        .strip_prefix('/')
        .is_some_and(|inside| closing_slash(inside).is_none());
    if unclosed && !after.trim().is_empty() {
        return Some("has no closing `/`, so its pattern ends at the first space".to_string());
    }
    let pattern = unslashed(pattern);
    if pattern.is_empty() {
        return Some("has no pattern, so it is the same for every line".to_string());
    }
    regex::Regex::new(pattern).err().map(|_| {
        "is not a valid regular expression, so the directive suppresses nothing".to_string()
    })
}

/// `pattern` without the slashes around it, both of which may be left out.
fn unslashed(pattern: &str) -> &str {
    match_str!(pattern {
        "/{inside}/" | "/{inside}" | "{inside}/" => inside,
        _ => pattern,
    })
}

/// Parse optional rule IDs from the remainder of a directive.
fn parse_rule_ids(rest: &str) -> Vec<String> {
    rest.split_whitespace()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Parse the options after `lang-check-begin`.
///
/// Options are space-separated (see [`next_option`]). Recognized prefixes:
/// - `lang:xx` → language override
/// - `type:xx` → document type override
/// - `check[a:b]` or `check[:b]` → line slice (0-indexed, like `[start:end]`)
/// - `match:/PATTERN/` → regex include filter
/// - `exclude:/PATTERN/` → regex exclude filter
/// - anything else → treated as a rule ID
fn parse_begin_options(mut rest: &str) -> BeginOptions {
    let mut opts = BeginOptions::default();

    while let Some((token, after)) = next_option(rest) {
        rest = after;
        match_str!(token {
            "block" => opts.block = true,
            "lang:{lang}" => opts.language = Some(lang.to_string()),
            "type:{dtype}" => opts.doc_type = Some(dtype.to_string()),
            "check[{slice}]" => {
                opts.line_slice = Some(parse_line_slice(slice).unwrap_or(NO_LINES));
            }
            "check[{_}" => opts.line_slice = Some(NO_LINES),
            // e.g. "match:/^>\s/"
            "match:{pattern}" => opts.match_pattern = Some(unslashed(pattern).to_string()),
            "exclude:{pattern}" => opts.exclude_pattern = Some(unslashed(pattern).to_string()),
            _ => opts.rule_ids.push(token.to_string()),
        });
    }

    opts
}

/// The first option of `rest`, and what follows it.
///
/// One word, or for `match:/` and `exclude:/` everything up to the slash that closes the
/// pattern, which may have spaces in it.
fn next_option(rest: &str) -> Option<(&str, &str)> {
    let rest = rest.trim_start();
    let closed = match_str!(rest {
        "match:/{pattern}" | "exclude:/{pattern}" => {
            closing_slash(pattern).map(|at| rest.len() - pattern.len() + at + 1)
        }
        _ => None,
    });
    let end = closed
        .or_else(|| rest.find(char::is_whitespace))
        .unwrap_or(rest.len());
    (end > 0).then(|| rest.split_at(end))
}

/// Where the first slash is that ends a word, and has no backslash before it.
///
/// Not one after another filter has begun: that closes the other pattern, not this one.
fn closing_slash(pattern: &str) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in pattern.char_indices() {
        let after = &pattern[at + c.len_utf8()..];
        if c == '/' && !escaped && (after.is_empty() || after.starts_with(char::is_whitespace)) {
            return Some(at);
        }
        if c.is_whitespace() && (after.starts_with("match:") || after.starts_with("exclude:")) {
            return None;
        }
        escaped = c == '\\' && !escaped;
    }
    None
}

/// The slice of a `check[…]` that cannot be read.
///
/// Such a region covers nothing. Without a slice it would run to its `lang-check-end` or
/// the end of the file, and hide every finding on the way.
const NO_LINES: (usize, usize) = (0, 0);

/// The `a:b` or `:b` of a `check[…]`.
fn parse_line_slice(slice: &str) -> Option<(usize, usize)> {
    let (start, end) = slice.split_once(':')?;
    let start = if start.is_empty() {
        0
    } else {
        start.parse().ok()?
    };
    Some((start, end.parse().ok()?))
}

/// The lines of `text` outside fenced blocks, each with its byte offset.
///
/// A directive inside a fence is an example of one. Documentation that shows
/// `lang-check-disable` would otherwise switch checking off for everything after it.
fn unfenced_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut fences = crate::text_util::FenceTracker::new();
    line_byte_offsets(text).filter(move |(_, line)| !fences.consume(line))
}

/// Iterate over lines in text, yielding (`byte_offset`, `line_content`) pairs.
fn line_byte_offsets(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split('\n').scan(0usize, |offset, line| {
        let start = *offset;
        *offset += line.len() + 1; // +1 for the newline
        Some((start, line))
    })
}

/// Return the byte offset of the start of the next line after `pos`.
fn next_line_start(text: &str, pos: usize) -> usize {
    text[pos..].find('\n').map_or(text.len(), |nl| pos + nl + 1)
}

/// Return the byte offset of the end of the line starting at `pos`.
fn line_end_at(text: &str, pos: usize) -> usize {
    text[pos..].find('\n').map_or(text.len(), |nl| pos + nl)
}

/// Advance `n` lines from `start` and return the byte offset of the end of the Nth line.
fn advance_n_lines(text: &str, start: usize, n: usize) -> usize {
    let mut pos = start;
    for _ in 0..n {
        match text[pos..].find('\n') {
            Some(nl) => pos = pos + nl + 1,
            None => return text.len(),
        }
    }
    // pos is now at the start of line n+1; the region covers up to here
    pos
}

/// Extract the line containing byte offset `pos` from `text`.
fn line_at(text: &str, pos: usize) -> &str {
    &text[line_start(text, pos)..line_end_at(text, pos)]
}

/// Resolve the effective language at a byte offset.
///
/// Directive regions with `lang:` take precedence over `ScopeParser` regions.
/// Returns `None` if neither system overrides the language at this position.
#[must_use]
pub fn resolve_language<'a>(
    byte_offset: usize,
    regions: &'a [DirectiveRegion],
    scope_regions: &'a [crate::scoping::ScopedRegion],
) -> Option<&'a str> {
    // Directive regions take precedence
    for region in regions {
        if region.byte_range.contains(&byte_offset)
            && let Some(ref lang) = region.options.language
        {
            return Some(lang.as_str());
        }
    }
    // Fall back to legacy scope parser
    crate::scoping::ScopeParser::language_at(scope_regions, byte_offset)
}

/// Check whether a diagnostic position passes the match/exclude regex filters.
///
/// A pattern that does not compile filters every line out, so the region
/// suppresses nothing. Ignoring it instead would leave the region unfiltered,
/// and a typo in `match:` would hide every finding in it.
fn line_matches_filters(text: &str, byte_pos: usize, opts: &BeginOptions) -> bool {
    let line = line_at(text, byte_pos);
    let compile = |pat: &str| {
        regex::Regex::new(pat)
            .inspect_err(|e| {
                tracing::debug!("Ignoring a lang-check-begin region: bad pattern: {e}");
            })
            .ok()
    };

    if let Some(ref pat) = opts.match_pattern {
        match compile(pat) {
            Some(re) if re.is_match(line) => {}
            _ => return false,
        }
    }

    if let Some(ref pat) = opts.exclude_pattern {
        match compile(pat) {
            Some(re) if !re.is_match(line) => {}
            _ => return false,
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_regions_parses_block_option() {
        let text = "% lang-check-begin block\nsome prose here\n% lang-check-end\nafter";
        let regions = IgnoreParser::block_regions(text);
        assert_eq!(regions.len(), 1, "one block region expected");
        let region = &regions[0];
        assert!(text[region.clone()].contains("some prose here"));
        assert!(!text[region.clone()].contains("after"));
    }

    #[test]
    fn block_regions_ignores_plain_begin() {
        // A `lang-check-begin` without the `block` token is not a force-merge region.
        let text = "% lang-check-begin lang:fr\nbonjour\n% lang-check-end";
        assert!(IgnoreParser::block_regions(text).is_empty());
    }

    fn make_diag(text: &str, needle: &str, rule_id: &str, unified_id: &str) -> Diagnostic {
        let start = text.find(needle).unwrap();
        Diagnostic {
            start_byte: start as u32,
            end_byte: (start + needle.len()) as u32,
            message: "test".to_string(),
            suggestions: vec![],
            rule_id: rule_id.to_string(),
            severity: 2,
            unified_id: unified_id.to_string(),
            confidence: 0.9,
            ..Diagnostic::default()
        }
    }

    #[test]
    fn parse_html_disable_enable() {
        let text = "Line one\n<!-- lang-check-disable -->\nBad text here\n<!-- lang-check-enable -->\nGood text";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert!(text[ranges[0].byte_range.clone()].contains("Bad text here"));
        assert!(!text[ranges[0].byte_range.clone()].contains("Good text"));
        assert!(ranges[0].rule_ids.is_empty());
    }

    #[test]
    fn parse_disable_next_line() {
        let text = "Line one\n<!-- lang-check-disable-next-line -->\nBad line\nGood line";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!(&text[ranges[0].byte_range.clone()], "Bad line");
    }

    #[test]
    fn parse_disable_with_rule_id() {
        let text =
            "<!-- lang-check-disable spelling.typo -->\nsome text\n<!-- lang-check-enable -->";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].rule_ids, vec!["spelling.typo"]);
    }

    #[test]
    fn parse_disable_multiple_rule_ids() {
        let text = "<!-- lang-check-disable spelling.typo grammar.article -->\ntext\n<!-- lang-check-enable -->";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].rule_ids, vec!["spelling.typo", "grammar.article"]);
    }

    #[test]
    fn parse_line_comment_format() {
        let text = "code\n// lang-check-disable\nsome text\n// lang-check-enable\nmore code";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert!(text[ranges[0].byte_range.clone()].contains("some text"));
    }

    #[test]
    fn parse_block_comment_format() {
        let text = "/* lang-check-disable-next-line */\nbad line\ngood line";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!(&text[ranges[0].byte_range.clone()], "bad line");
    }

    #[test]
    fn parse_latex_comment_format() {
        let text = "% lang-check-disable\nbad text\n% lang-check-enable\ngood text";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert!(text[ranges[0].byte_range.clone()].contains("bad text"));
    }

    #[test]
    fn unclosed_disable_extends_to_eof() {
        let text = "Good text\n<!-- lang-check-disable -->\nBad text\nMore bad text";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].byte_range.end, text.len());
    }

    #[test]
    fn no_directives_no_ranges() {
        let text = "Just normal text\nwith no directives.";
        let ranges = IgnoreParser::parse(text);
        assert!(ranges.is_empty());
    }

    #[test]
    fn should_ignore_all_rules() {
        let text = "Hello\n<!-- lang-check-disable -->\nBad text\n<!-- lang-check-enable -->\nGood";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);

        let d_inside = make_diag(text, "Bad", "some_rule", "spelling.typo");
        assert!(IgnoreParser::should_ignore(&d_inside, &ranges));

        let d_outside = make_diag(text, "Hello", "some_rule", "spelling.typo");
        assert!(!IgnoreParser::should_ignore(&d_outside, &ranges));
    }

    #[test]
    fn should_ignore_specific_rule_only() {
        let text =
            "<!-- lang-check-disable spelling.typo -->\nBad text\n<!-- lang-check-enable -->";
        let ranges = IgnoreParser::parse(text);

        let d_match = make_diag(text, "Bad", "harper::spelling", "spelling.typo");
        assert!(IgnoreParser::should_ignore(&d_match, &ranges));

        let d_no_match = make_diag(text, "Bad", "grammar_check", "grammar.article");
        assert!(!IgnoreParser::should_ignore(&d_no_match, &ranges));
    }

    #[test]
    fn disable_next_line_with_rule_id() {
        let text = "// lang-check-disable-next-line grammar.article\nThe the error\nClean line";
        let ranges = IgnoreParser::parse(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!(&text[ranges[0].byte_range.clone()], "The the error");
        assert_eq!(ranges[0].rule_ids, vec!["grammar.article"]);
    }

    // ── Begin/End directive tests ────────────────────────────────────

    #[test]
    fn parse_begin_end_basic() {
        let text = "Good\n<!-- lang-check-begin -->\nBad text\n<!-- lang-check-end -->\nGood";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);
        let region_text = &text[resolved.regions[0].byte_range.clone()];
        assert!(region_text.contains("Bad text"));
        assert!(!region_text.contains("Good"));
    }

    #[test]
    fn parse_begin_with_rule_ids() {
        let text = "<!-- lang-check-begin spelling.typo -->\ntext\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);
        assert_eq!(resolved.regions[0].options.rule_ids, vec!["spelling.typo"]);
    }

    #[test]
    fn parse_begin_with_lang() {
        let text = "<!-- lang-check-begin lang:fr -->\nTexte\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);
        assert_eq!(resolved.regions[0].options.language, Some("fr".to_string()));
    }

    #[test]
    fn parse_begin_with_line_count() {
        let text = "<!-- lang-check-begin check[:2] -->\nLine one\nLine two\nLine three";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);
        let region_text = &text[resolved.regions[0].byte_range.clone()];
        assert!(region_text.contains("Line one"));
        assert!(region_text.contains("Line two"));
        assert!(!region_text.contains("Line three"));
    }

    #[test]
    fn parse_begin_with_match_exclude() {
        let text =
            "<!-- lang-check-begin match:/^>/ exclude:/TODO/ -->\ntext\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);
        assert_eq!(
            resolved.regions[0].options.match_pattern,
            Some("^>".to_string())
        );
        assert_eq!(
            resolved.regions[0].options.exclude_pattern,
            Some("TODO".to_string())
        );
    }

    /// What is reported of `text`, as the text it stands on and a part of the message.
    fn reported(text: &str) -> Vec<(&str, String)> {
        IgnoreParser::problems(text)
            .into_iter()
            .map(|p| (&text[p.byte_range], p.message))
            .collect()
    }

    #[test]
    fn what_a_directive_cannot_do_is_reported_where_it_stands() {
        for (directive, part, why) in [
            (
                "disabled",
                "lang-check-disabled",
                "`lang-check-disable` meant",
            ),
            (
                "disable-nextline a.b",
                "lang-check-disable-nextline",
                "`lang-check-disable-next-line` meant",
            ),
            ("disable-file", "lang-check-disable-file", "is no directive"),
            ("emd", "lang-check-emd", "`lang-check-end` meant"),
            ("begin lang:de check[x:2]", "check[x:2]", "cannot be read"),
            ("begin check[:2", "check[:2", "cannot be read"),
            ("begin check[2:1] a.b", "check[2:1]", "covers no line"),
            ("begin match:/[/", "match:/[/", "regular expression"),
            ("begin exclude:// a.b", "exclude://", "no pattern"),
            ("begin match:/a b.c", "match:/a", "no closing"),
        ] {
            let text = format!("Größe.\n  <!-- lang-check-{directive} -->\nText.\n");
            let found = reported(&text);
            assert_eq!(found.len(), 1, "{directive}: {found:?}");
            assert_eq!(found[0].0, part);
            assert!(found[0].1.contains(why), "{}", found[0].1);
        }
    }

    #[test]
    fn a_sound_directive_or_another_comment_is_not_reported() {
        for comment in [
            "lang-check-disable",
            "lang-check-disable-next-line spelling.typo",
            "lang-check-enable",
            "lang-check-end",
            "lang-check-begin lang:de type:latex block a.b check[:1] check[2:5]",
            "lang-check-begin match:/^a b/ exclude:/c\\/ d/ a.b",
            "lang-check-begin match:^> exclude:/TODO",
            "lang: fr",
            "@lang: fr",
            "language settings",
            "lang-check-str-match is the macro",
            "lang-check-server",
            "lang-check",
        ] {
            assert_eq!(reported(&format!("% {comment}\n")), [], "{comment}");
        }
        let fenced = "```\n<!-- lang-check-disabled -->\n```\nlang-check-disabled\n";
        assert_eq!(reported(fenced), []);
    }

    #[test]
    fn a_directive_name_is_a_whole_word() {
        for name in [
            "lang-check-disabled",
            "lang-check-disable-nextline",
            "lang-check-disable-next-lines",
            "lang-check-enabled-by-nobody",
            "lang-check-beginner",
            "lang-check-endless",
        ] {
            assert_eq!(IgnoreParser::parse_directives(&format!("% {name} x")), []);
        }
        let read = IgnoreParser::parse_directives("% lang-check-disable\ta.rule\n%lang-check-end");
        assert_eq!(read.len(), 2, "{read:?}");
        assert_eq!(read[0].rule_ids, ["a.rule"]);
    }

    #[test]
    fn a_filter_needs_neither_of_its_slashes() {
        for (token, pattern) in [
            ("/^>/", "^>"),
            ("^>", "^>"),
            ("/^>", "^>"),
            ("^>/", "^>"),
            ("//", ""),
            ("/", ""),
            ("", ""),
            ("//a//", "/a/"),
        ] {
            let options = parse_begin_options(&format!("match:{token} exclude:{token}"));
            assert_eq!(options.match_pattern.as_deref(), Some(pattern), "{token}");
            assert_eq!(options.exclude_pattern.as_deref(), Some(pattern), "{token}");
            assert_eq!(options.rule_ids, [] as [String; 0], "{token}");
        }
    }

    #[test]
    fn a_filter_pattern_may_have_spaces_and_slashes_in_it() {
        for (option, pattern) in [
            ("/^teh foo/", "^teh foo"),
            ("/a  b\tc/", "a  b\tc"),
            ("/a/b c/", "a/b c"),
            (r"/a\/ b/", r"a\/ b"),
            (r"/a \\/", r"a \\"),
            ("/日本 é/", "日本 é"),
        ] {
            let options =
                parse_begin_options(&format!("match:{option} a.rule exclude:{option} lang:de"));
            assert_eq!(options.match_pattern.as_deref(), Some(pattern), "{option}");
            assert_eq!(
                options.exclude_pattern.as_deref(),
                Some(pattern),
                "{option}"
            );
            assert_eq!(options.rule_ids, ["a.rule"], "{option}");
            assert_eq!(options.language.as_deref(), Some("de"), "{option}");
        }
        // Never closed: one word, as without slashes.
        let options = parse_begin_options("match:/^a b.rule");
        assert_eq!(options.match_pattern.as_deref(), Some("^a"));
        assert_eq!(options.rule_ids, ["b.rule"]);
        let options = parse_begin_options("match:/^a exclude:/b c/");
        assert_eq!(options.match_pattern.as_deref(), Some("^a"));
        assert_eq!(options.exclude_pattern.as_deref(), Some("b c"));
    }

    #[test]
    fn a_slice_that_cannot_be_read_covers_nothing() {
        for slice in [
            "check[x:2]",
            "check[-1:2]",
            "check[1:x]",
            "check[1:]",
            "check[2]",
            "check[]",
            "check[:2",
            "check[2:1]",
        ] {
            for options in [slice.to_string(), format!("spelling.typo {slice} lang:de")] {
                let text = format!("% lang-check-begin {options}\nBad line\nBad line\n");
                let directives = IgnoreParser::parse_directives(&text);
                let regions = IgnoreParser::resolve_all(&text, &directives).regions;
                assert_eq!(regions, [], "{options}");
            }
        }
    }

    #[test]
    fn parse_begin_multiple_options() {
        let text =
            "<!-- lang-check-begin lang:de spelling.typo check[:3] -->\nZeile\nZwei\nDrei\nVier";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);
        let opts = &resolved.regions[0].options;
        assert_eq!(opts.language, Some("de".to_string()));
        assert_eq!(opts.rule_ids, vec!["spelling.typo"]);
        assert_eq!(opts.line_slice, Some((0, 3)));
    }

    #[test]
    fn parse_begin_unclosed_extends_to_eof() {
        let text = "Good\n<!-- lang-check-begin -->\nBad text\nMore bad text";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);
        assert_eq!(resolved.regions[0].byte_range.end, text.len());
    }

    #[test]
    fn begin_end_suppress_all() {
        let text = "Good\n<!-- lang-check-begin -->\nBad text\n<!-- lang-check-end -->\nGood";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        let d_inside = make_diag(text, "Bad", "some_rule", "spelling.typo");
        assert!(IgnoreParser::should_ignore_by_region(
            &d_inside,
            text,
            &resolved.regions
        ));

        let d_outside = make_diag(text, "Good", "some_rule", "spelling.typo");
        assert!(!IgnoreParser::should_ignore_by_region(
            &d_outside,
            text,
            &resolved.regions
        ));
    }

    #[test]
    fn begin_end_suppress_specific_rule() {
        let text = "<!-- lang-check-begin spelling.typo -->\nBad text\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        let d_match = make_diag(text, "Bad", "harper::spelling", "spelling.typo");
        assert!(IgnoreParser::should_ignore_by_region(
            &d_match,
            text,
            &resolved.regions
        ));

        let d_no_match = make_diag(text, "Bad", "grammar_check", "grammar.article");
        assert!(!IgnoreParser::should_ignore_by_region(
            &d_no_match,
            text,
            &resolved.regions
        ));
    }

    #[test]
    fn begin_line_count_no_end_needed() {
        let text = "<!-- lang-check-begin check[:1] -->\nBad line\nGood line";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);
        assert_eq!(resolved.regions.len(), 1);

        let d_bad = make_diag(text, "Bad", "r", "spelling.typo");
        assert!(IgnoreParser::should_ignore_by_region(
            &d_bad,
            text,
            &resolved.regions
        ));

        let d_good = make_diag(text, "Good", "r", "spelling.typo");
        assert!(!IgnoreParser::should_ignore_by_region(
            &d_good,
            text,
            &resolved.regions
        ));
    }

    #[test]
    fn begin_end_with_match_filter() {
        let text = "<!-- lang-check-begin match:/^>/ -->\n> Quoted line\nNormal line\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        // Diagnostic on the quoted line — should be suppressed
        let d_quoted = make_diag(text, "Quoted", "r", "spelling.typo");
        assert!(IgnoreParser::should_ignore_by_region(
            &d_quoted,
            text,
            &resolved.regions
        ));

        // Diagnostic on the normal line — should NOT be suppressed
        let d_normal = make_diag(text, "Normal", "r", "spelling.typo");
        assert!(!IgnoreParser::should_ignore_by_region(
            &d_normal,
            text,
            &resolved.regions
        ));
    }

    #[test]
    fn begin_end_with_exclude_filter() {
        let text = "<!-- lang-check-begin exclude:/TODO/ -->\nCheck this\nTODO skip this\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        // "Check this" — should be suppressed
        let d_check = make_diag(text, "Check", "r", "spelling.typo");
        assert!(IgnoreParser::should_ignore_by_region(
            &d_check,
            text,
            &resolved.regions
        ));

        // "TODO skip this" — excluded, should NOT be suppressed
        let d_todo = make_diag(text, "TODO", "r", "spelling.typo");
        assert!(!IgnoreParser::should_ignore_by_region(
            &d_todo,
            text,
            &resolved.regions
        ));
    }

    #[test]
    fn mixed_disable_and_begin() {
        let text = "<!-- lang-check-disable -->\nDisabled\n<!-- lang-check-enable -->\n<!-- lang-check-begin -->\nBegin region\n<!-- lang-check-end -->\nClean";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        // Legacy disable range
        assert_eq!(resolved.ignore_ranges.len(), 1);
        assert!(text[resolved.ignore_ranges[0].byte_range.clone()].contains("Disabled"));

        // Begin/end region
        assert_eq!(resolved.regions.len(), 1);
        assert!(text[resolved.regions[0].byte_range.clone()].contains("Begin region"));

        // Both systems suppress their respective content
        let d_disabled = make_diag(text, "Disabled", "r", "spelling.typo");
        assert!(IgnoreParser::should_ignore(
            &d_disabled,
            &resolved.ignore_ranges
        ));

        let d_begin = make_diag(text, "Begin region", "r", "spelling.typo");
        assert!(IgnoreParser::should_ignore_by_region(
            &d_begin,
            text,
            &resolved.regions
        ));

        let d_clean = make_diag(text, "Clean", "r", "spelling.typo");
        assert!(!IgnoreParser::should_ignore(
            &d_clean,
            &resolved.ignore_ranges
        ));
        assert!(!IgnoreParser::should_ignore_by_region(
            &d_clean,
            text,
            &resolved.regions
        ));
    }

    #[test]
    fn nested_begin_end() {
        let text = "<!-- lang-check-begin -->\nOuter\n<!-- lang-check-begin spelling.typo -->\nInner\n<!-- lang-check-end -->\nStill outer\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        // Two regions: the inner one closes first (stack semantics)
        assert_eq!(resolved.regions.len(), 2);

        // Inner region has spelling.typo filter
        let inner = resolved
            .regions
            .iter()
            .find(|r| !r.options.rule_ids.is_empty())
            .unwrap();
        assert_eq!(inner.options.rule_ids, vec!["spelling.typo"]);
        assert!(text[inner.byte_range.clone()].contains("Inner"));

        // Outer region has no rule filter (suppress all)
        let outer = resolved
            .regions
            .iter()
            .find(|r| r.options.rule_ids.is_empty())
            .unwrap();
        assert!(text[outer.byte_range.clone()].contains("Outer"));
        assert!(text[outer.byte_range.clone()].contains("Still outer"));
    }

    #[test]
    fn lang_override_does_not_suppress() {
        // A region with only lang: and no rule_ids should NOT suppress diagnostics
        let text = "<!-- lang-check-begin lang:fr -->\nTexte\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        let d = make_diag(text, "Texte", "r", "spelling.typo");
        assert!(!IgnoreParser::should_ignore_by_region(
            &d,
            text,
            &resolved.regions
        ));
    }

    #[test]
    fn resolve_language_directive_takes_precedence() {
        let text = "<!-- lang-check-begin lang:fr -->\nTexte\n<!-- lang-check-end -->";
        let directives = IgnoreParser::parse_directives(text);
        let resolved = IgnoreParser::resolve_all(text, &directives);

        let texte_offset = text.find("Texte").unwrap();

        // Directive region provides French
        assert_eq!(
            resolve_language(texte_offset, &resolved.regions, &[]),
            Some("fr")
        );

        // Before the region — no override
        assert_eq!(resolve_language(0, &resolved.regions, &[]), None);
    }

    #[test]
    fn a_filter_pattern_that_does_not_compile_suppresses_nothing() {
        // A typo in `match:` once left the region unfiltered, hiding every
        // finding in it.
        for option in ["match:/[/", "exclude:/(/"] {
            let text =
                format!("<!-- lang-check-begin {option} -->\nBad line\n<!-- lang-check-end -->");
            let directives = IgnoreParser::parse_directives(&text);
            let resolved = IgnoreParser::resolve_all(&text, &directives);
            let d = make_diag(&text, "Bad", "r", "spelling.typo");
            assert!(
                !IgnoreParser::should_ignore_by_region(&d, &text, &resolved.regions),
                "{option}"
            );
        }
    }

    #[test]
    fn a_region_that_says_how_to_read_its_text_suppresses_nothing() {
        for (options, suppressed) in [
            ("lang:de", false),
            ("type:latex", false),
            ("block", false),
            ("block spelling.typo", true),
            ("type:latex match:/line$/", true),
            ("", true),
        ] {
            let text =
                format!("<!-- lang-check-begin {options} -->\nBad line\n<!-- lang-check-end -->\n");
            let resolved = IgnoreParser::resolve_all(&text, &IgnoreParser::parse_directives(&text));
            let d = make_diag(&text, "Bad", "r", "spelling.typo");
            assert_eq!(
                IgnoreParser::should_ignore_by_region(&d, &text, &resolved.regions),
                suppressed,
                "lang-check-begin {options}"
            );
        }
    }
}
