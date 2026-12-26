use crate::checker::{Diagnostic, Severity};
use anyhow::{Result, bail};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use tracing::{debug, warn};

use super::{Engine, subprocess};

pub struct ProselintEngine {
    config_path: Option<String>,
    /// The workspace, where it runs.
    folder: Option<PathBuf>,
}

impl ProselintEngine {
    #[must_use]
    pub const fn new(config_path: Option<String>, folder: Option<PathBuf>) -> Self {
        Self {
            config_path,
            folder,
        }
    }
}

/// Top-level JSON output from `proselint check -o json`.
#[derive(Deserialize)]
struct ProselintOutput {
    result: HashMap<String, ProselintFileResult>,
}

/// Per-file result — either diagnostics or an error.
#[derive(Deserialize)]
#[serde(untagged)]
enum ProselintFileResult {
    Ok {
        diagnostics: Vec<ProselintDiagnostic>,
    },
    Err {
        error: ProselintError,
    },
}

#[derive(Deserialize)]
struct ProselintDiagnostic {
    check_path: String,
    message: String,
    /// Character offsets [start, end] in padded content (shifted by +1).
    span: (usize, usize),
    /// Suggested replacement text, or null.
    replacements: Option<String>,
}

#[derive(Deserialize)]
struct ProselintError {
    message: String,
}

/// Convert proselint's character-offset span (1-based due to `"\n"` padding)
/// to byte offsets in the original text.
///
/// Proselint internally pads content as `"\n" + content + "\n"`, so all span
/// values are shifted by +1 character. We subtract 1 to get the offset into
/// the original text, then convert from char offset to byte offset.
#[allow(clippy::cast_possible_truncation)]
fn char_span_to_byte_range(text: &str, span: (usize, usize)) -> (u32, u32) {
    // Subtract the 1-char padding offset
    let char_start = span.0.saturating_sub(1);
    let char_end = span.1.saturating_sub(1);

    let mut byte_start = text.len();
    let mut byte_end = text.len();

    for (i, (byte_idx, _)) in text.char_indices().enumerate() {
        if i == char_start {
            byte_start = byte_idx;
        }
        if i == char_end {
            byte_end = byte_idx;
            break;
        }
    }

    (byte_start as u32, byte_end as u32)
}

#[async_trait::async_trait]
impl Engine for ProselintEngine {
    fn name(&self) -> &'static str {
        "proselint"
    }

    fn supported_languages(&self) -> Vec<String> {
        vec!["en".to_string()]
    }

    async fn check(&mut self, text: &str, _language_id: &str) -> Result<Vec<Diagnostic>> {
        use tokio::process::Command;

        let mut cmd = Command::new("proselint");
        cmd.arg("check").arg("-o").arg("json");

        if let Some(cfg) = &self.config_path {
            cmd.arg("--config").arg(cfg);
        }

        // Failures are errors, not empty answers: an empty answer is cached
        // and reads as clean prose. The orchestrator logs and reports them.
        let output = subprocess::run(&mut cmd, self.folder.as_deref(), text.as_bytes()).await?;

        // Exit code 0 = clean, 1 = found errors (both normal)
        // Exit code >= 2 = actual error
        let code = output.status.code().unwrap_or(4);
        if code >= 2 {
            bail!(
                "proselint exited with {code}: {}",
                subprocess::first_line(&output.stderr)
            );
        }

        let stdout = output.stdout;
        if stdout.trim().is_empty() {
            return Ok(vec![]);
        }

        // Proselint may output JSON twice (a known quirk); use a streaming
        // deserializer to parse only the first valid JSON object.
        let mut de = serde_json::Deserializer::from_str(&stdout).into_iter::<ProselintOutput>();
        let parsed: ProselintOutput = match de.next() {
            Some(Ok(o)) => o,
            Some(Err(e)) => {
                debug!(stdout = %stdout, "Raw proselint output");
                bail!("proselint wrote output that is not its JSON report: {e}");
            }
            None => return Ok(vec![]),
        };

        let mut diagnostics = Vec::new();
        for file_result in parsed.result.into_values() {
            match file_result {
                ProselintFileResult::Ok { diagnostics: diags } => {
                    for d in diags {
                        let (start_byte, end_byte) = char_span_to_byte_range(text, d.span);
                        let suggestions = d.replacements.map_or_default(|r| vec![r]);

                        diagnostics.push(Diagnostic {
                            start_byte,
                            end_byte,
                            message: d.message,
                            suggestions,
                            rule_id: format!("proselint.{}", d.check_path),
                            severity: Severity::Warning as i32,
                            unified_id: String::new(),
                            confidence: 0.7,
                            language: String::new(),
                            pack_installable: false,
                        });
                    }
                }
                ProselintFileResult::Err { error } => {
                    warn!(msg = error.message, "Proselint reported a file error");
                }
            }
        }

        Ok(diagnostics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_span_basic() {
        let text = "Hello world";
        // proselint span would be (7, 12) for "world" (1-based offset from padding)
        let (start, end) = char_span_to_byte_range(text, (7, 12));
        assert_eq!(start, 6);
        assert_eq!(end, 11);
        assert_eq!(&text[start as usize..end as usize], "world");
    }

    #[test]
    fn char_span_start_of_text() {
        let text = "Hello";
        // proselint span (1, 6) for "Hello" (padded +1)
        let (start, end) = char_span_to_byte_range(text, (1, 6));
        assert_eq!(start, 0);
        assert_eq!(end, 5);
        assert_eq!(&text[start as usize..end as usize], "Hello");
    }

    #[test]
    fn char_span_unicode() {
        let text = "café latte";
        // "latte" starts at char index 5, span would be (6, 11) with padding
        let (start, end) = char_span_to_byte_range(text, (6, 11));
        assert_eq!(&text[start as usize..end as usize], "latte");
    }

    #[test]
    fn char_span_clamped() {
        let text = "short";
        let (start, end) = char_span_to_byte_range(text, (1, 100));
        assert_eq!(start, 0);
        assert_eq!(end as usize, text.len());
    }

    #[test]
    fn proselint_diagnostic_deserializes() {
        let json = r#"{
            "check_path": "uncomparables",
            "message": "Comparison of an uncomparable: 'very unique'.",
            "span": [10, 21],
            "replacements": "unique",
            "pos": [1, 9]
        }"#;
        let d: ProselintDiagnostic = serde_json::from_str(json).unwrap();
        assert_eq!(d.check_path, "uncomparables");
        assert_eq!(d.span, (10, 21));
        assert_eq!(d.replacements.as_deref(), Some("unique"));
    }

    #[test]
    fn proselint_diagnostic_null_replacements() {
        let json = r#"{
            "check_path": "hedging",
            "message": "Hedging: 'I think'.",
            "span": [1, 8],
            "replacements": null,
            "pos": [1, 0]
        }"#;
        let d: ProselintDiagnostic = serde_json::from_str(json).unwrap();
        assert!(d.replacements.is_none());
    }

    #[test]
    fn proselint_full_output_deserializes() {
        let json = r#"{
            "result": {
                "<stdin>": {
                    "diagnostics": [
                        {
                            "check_path": "uncomparables",
                            "message": "Comparison of an uncomparable.",
                            "span": [10, 21],
                            "replacements": "unique",
                            "pos": [1, 9]
                        }
                    ]
                }
            }
        }"#;
        let output: ProselintOutput = serde_json::from_str(json).unwrap();
        assert_eq!(output.result.len(), 1);
        match &output.result["<stdin>"] {
            ProselintFileResult::Ok { diagnostics } => {
                assert_eq!(diagnostics.len(), 1);
                assert_eq!(diagnostics[0].check_path, "uncomparables");
            }
            ProselintFileResult::Err { .. } => panic!("expected Ok"),
        }
    }

    #[test]
    fn proselint_error_result_deserializes() {
        let json = r#"{
            "result": {
                "<stdin>": {
                    "error": {
                        "code": -31997,
                        "message": "Some error occurred"
                    }
                }
            }
        }"#;
        let output: ProselintOutput = serde_json::from_str(json).unwrap();
        match &output.result["<stdin>"] {
            ProselintFileResult::Err { error } => {
                assert_eq!(error.message, "Some error occurred");
            }
            ProselintFileResult::Ok { .. } => panic!("expected Err"),
        }
    }

    /// Live integration test — requires `proselint` installed.
    /// Run with: `cargo test proselint_engine_live -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn proselint_engine_live() -> Result<()> {
        let mut engine = ProselintEngine::new(None, None);
        let text = "This is very unique and extremely obvious.";
        let diagnostics = engine.check(text, "en-US").await?;

        println!("Proselint returned {} diagnostics:", diagnostics.len());
        for d in &diagnostics {
            println!(
                "  [{}-{}] {} (rule: {}, suggestions: {:?})",
                d.start_byte, d.end_byte, d.message, d.rule_id, d.suggestions
            );
        }

        assert!(
            !diagnostics.is_empty(),
            "Expected at least 1 diagnostic from proselint"
        );
        assert!(diagnostics[0].rule_id.starts_with("proselint."));
        Ok(())
    }
}
