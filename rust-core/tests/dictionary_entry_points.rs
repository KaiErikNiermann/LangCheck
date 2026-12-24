//! The command line and the language server accept the words the config names.
//!
//! Each once built its dictionary by itself and skipped `dictionaries.add_to`
//! and the site's words. The browser and VS Code server's side of the same
//! settings is in `server_protocol.rs`.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

#[path = "common/lsp.rs"]
mod lsp;
use lsp::Server;

const TEXT: &str = "The blorp met the wrodle and the vrije at the cafe.\n";

/// A workspace where `blorp` is in terms.txt, `wrodle` in LangCheck's own
/// dictionary and `vrije` in the site's.
fn workspace(dictionaries: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, content: &str| std::fs::write(dir.path().join(path), content).unwrap();
    std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
    write(
        ".languagecheck.yaml",
        &format!("dictionaries:\n{dictionaries}"),
    );
    write(".languagecheck/dictionary.txt", "wrodle\n");
    write(
        ".languagecheck/site-dictionary.txt",
        "# site: typst\n# received: 1791932040\n# dropped: 0\nvrije\n",
    );
    write("terms.txt", "blorp\n");
    write("a.md", TEXT);
    dir
}

/// Which of the three words are reported by the command line.
fn cli(root: &Path) -> Vec<&'static str> {
    let output = Command::new(env!("CARGO_BIN_EXE_language-check"))
        .args(["check", "--format", "json", "a.md"])
        .current_dir(root)
        .output()
        .unwrap();
    let found: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    words(found.iter().map(|d| &d["message"]))
}

fn words<'a>(messages: impl Iterator<Item = &'a Value>) -> Vec<&'static str> {
    let messages: Vec<&str> = messages.filter_map(Value::as_str).collect();
    ["blorp", "wrodle", "vrije"]
        .into_iter()
        .filter(|word| messages.iter().any(|m| m.contains(&format!("`{word}`"))))
        .collect()
}

/// Opens `a.md` in `server`, and returns which of the three words it reports.
fn open(server: &mut Server, root: &Path) -> Vec<&'static str> {
    let uri = format!("file://{}", root.join("a.md").display());
    server.send(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "processId": null,
            "rootUri": format!("file://{}", root.display()),
            "capabilities": {},
        }}),
    );
    server.until(|m| m["id"] == 1);
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    server.send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {"textDocument": {
            "uri": uri, "languageId": "markdown", "version": 1, "text": TEXT,
        }},
    }));
    let seen = server.until(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri.as_str()
    });
    let diagnostics = seen.last().unwrap()["params"]["diagnostics"].as_array();
    words(diagnostics.unwrap().iter().map(|d| &d["message"]))
}

/// Asks `server` to add `word`, and returns what it sent up to its answer.
fn add(server: &mut Server, word: &str) -> Vec<Value> {
    server.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "workspace/executeCommand",
        "params": {"command": "langCheck.addDictionaryWord", "arguments": [word]},
    }));
    server.until(|m| m["id"] == 2)
}

/// What the server told the person about their word. It need not come out ahead
/// of the answer, so this waits for it when it has not been seen yet.
fn told(server: &Server, mut seen: Vec<Value>) -> String {
    let is_message = |m: &Value| m["method"] == "window/showMessage";
    if !seen.iter().any(is_message) {
        seen = server.until(is_message);
    }
    let message = seen.iter().find(|m| is_message(m)).unwrap();
    message["params"]["message"].as_str().unwrap().to_string()
}

#[test]
fn the_same_words_are_accepted_everywhere() {
    for (dictionaries, reported) in [
        ("  site: merge\n", vec!["blorp"]),
        ("  site: ignore\n", vec!["blorp", "vrije"]),
        ("  site: only\n", vec!["blorp", "wrodle"]),
        ("  add_to: terms.txt\n", vec![]),
        ("  site: only\n  add_to: terms.txt\n", vec!["wrodle"]),
    ] {
        let dir = workspace(dictionaries);
        assert_eq!(cli(dir.path()), reported, "command line, {dictionaries}");
        let seen = open(&mut Server::start(), dir.path());
        assert_eq!(seen, reported, "language server, {dictionaries}");
    }
}

#[test]
fn the_language_server_adds_a_word_where_the_config_says() {
    let dir = workspace("  add_to: terms.txt\n");
    let mut server = Server::start();
    open(&mut server, dir.path());
    add(&mut server, "Zorbat");
    let read = |path: &str| std::fs::read_to_string(dir.path().join(path)).unwrap();
    assert_eq!(read("terms.txt"), "blorp\nZorbat\n");
    assert_eq!(read(".languagecheck/dictionary.txt"), "wrodle\n");
}

#[test]
fn the_language_server_says_why_a_word_was_not_added() {
    for dictionaries in ["  site: only\n", "  add_to: site\n"] {
        let dir = workspace(dictionaries);
        let mut server = Server::start();
        open(&mut server, dir.path());
        let seen = add(&mut server, "Zorbat");
        let told = told(&server, seen);
        assert!(told.contains("dictionaries."), "{dictionaries}: {told}");
        let own = std::fs::read_to_string(dir.path().join(".languagecheck/dictionary.txt"));
        assert_eq!(own.unwrap(), "wrodle\n", "{dictionaries}");
    }
}
