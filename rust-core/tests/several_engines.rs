//! Several custom checkers in one config, through the engines the config starts.
//!
//! Every external provider is one kind of engine and every WASM plugin another,
//! so what is kept per engine has to tell two of a kind apart.

use lang_check::checker::Diagnostic;
use lang_check::config::Config;
use lang_check::orchestrator::Orchestrator;

const WORDY: &str = "We met in order to talk.";

/// An orchestrator on the engines of `engines`, the YAML of an `engines:` key.
fn orchestrator(engines: &str) -> Orchestrator {
    let yaml = format!("engines:\n  harper: false\n{engines}");
    let config = Config::parse_text(&yaml, std::path::Path::new("."), "yaml").unwrap();
    Orchestrator::new(config)
}

fn rule_ids(found: &[Diagnostic]) -> Vec<&str> {
    found.iter().map(|d| d.rule_id.as_str()).collect()
}

/// Two plugins of one file, which find the same phrase.
fn two_plugins() -> Orchestrator {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../plugins/wordiness-check/wordiness-check.wasm");
    let path = path.display();
    orchestrator(&format!(
        "  wasm_plugins:\n    - {{name: one, path: '{path}'}}\n    - {{name: two, path: '{path}'}}\n"
    ))
}

#[tokio::test]
async fn every_plugin_is_asked() {
    let mut orchestrator = two_plugins();
    // Twice: the second answer comes from the result cache.
    for _ in 0..2 {
        let found = orchestrator.check(WORDY, "en-US").await.unwrap();
        assert_eq!(
            rule_ids(&found),
            ["wasm.one.wordiness", "wasm.two.wordiness"]
        );
    }
}

#[cfg(unix)]
mod external {
    use super::*;

    /// A provider that runs `script`, as an entry of `engines.external`.
    fn provider(name: &str, script: &str) -> String {
        format!(
            "    - name: {name}\n      command: /bin/sh\n      args:\n        - -c\n        - |-\n          \
             cat >/dev/null; {script}\n"
        )
    }

    /// Prints one finding over the bytes `start..end`.
    fn finds(start: u32, end: u32) -> String {
        format!(r#"echo '[{{"start_byte":{start},"end_byte":{end},"message":"m","rule_id":"r"}}]'"#)
    }

    #[tokio::test]
    async fn every_provider_is_asked() {
        let mut orchestrator = orchestrator(&format!(
            "  external:\n{}{}",
            provider("one", &finds(0, 2)),
            provider("two", &finds(3, 6)),
        ));
        for _ in 0..2 {
            let found = orchestrator.check(WORDY, "en-US").await.unwrap();
            assert_eq!(rule_ids(&found), ["external.one.r", "external.two.r"]);
        }
    }

    #[tokio::test]
    async fn a_failing_provider_does_not_take_the_health_of_another() {
        let mut orchestrator = orchestrator(&format!(
            "  external:\n{}{}",
            provider("broken", "exit 3"),
            provider("fine", &finds(0, 2)),
        ));
        orchestrator.check(WORDY, "en-US").await.unwrap();
        let health: Vec<_> = orchestrator
            .engine_health_report()
            .into_iter()
            .map(|h| (h.name, h.status))
            .collect();
        assert_eq!(
            health,
            [
                ("external.broken".to_string(), "degraded".to_string()),
                ("external.fine".to_string(), "ok".to_string()),
            ]
        );
    }
}
