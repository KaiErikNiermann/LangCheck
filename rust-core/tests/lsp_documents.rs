//! What `language-check-server --lsp` publishes for an open document.

use std::path::Path;

use serde_json::{Value, json};

#[path = "common/lsp.rs"]
mod lsp;
use lsp::{Server, file_uri};

const HARPER_ALONE: &str =
    "engines:\n  harper:\n    enabled: true\n  languagetool:\n    enabled: false\n";

/// A server on a workspace with `config`, and Harper as its one engine.
fn serve(workspace: &Path, config: &str) -> Server {
    std::fs::write(
        workspace.join(".languagecheck.yaml"),
        format!("{HARPER_ALONE}{config}"),
    )
    .unwrap();
    let mut server = Server::start();
    server.send(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "processId": null, "rootUri": file_uri(workspace), "capabilities": {},
        }}),
    );
    server.until(|m| m["id"] == 1);
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    server
}

/// The misspelled words the server publishes next for `path`, which holds `text`.
fn published(server: &Server, path: &Path, text: &str) -> Vec<String> {
    let uri = file_uri(path);
    let messages = server.until(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri.as_str()
    });
    // Positions count UTF-16 units.
    let lines: Vec<Vec<u16>> = text.lines().map(|l| l.encode_utf16().collect()).collect();
    let at = |place: &Value| {
        let part = |name: &str| usize::try_from(place[name].as_u64().unwrap()).unwrap();
        (part("line"), part("character"))
    };
    messages.last().unwrap()["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "spelling.typo")
        .map(|d| {
            let ((line, start), (_, end)) = (at(&d["range"]["start"]), at(&d["range"]["end"]));
            String::from_utf16(&lines[line][start..end]).unwrap()
        })
        .collect()
}

fn open(server: &mut Server, path: &Path, language: &str, text: &str) -> Vec<String> {
    server.send(
        &json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": {
                "uri": file_uri(path), "languageId": language, "version": 1, "text": text,
            },
        }}),
    );
    published(server, path, text)
}

/// The server checks the document again after a notification, which `published` waits for.
fn save(server: &mut Server, path: &Path, text: &str) -> Vec<String> {
    server.send(
        &json!({"jsonrpc": "2.0", "method": "textDocument/didSave", "params": {
            "textDocument": { "uri": file_uri(path) },
        }}),
    );
    published(server, path, text)
}

#[test]
fn a_changed_dictionary_or_config_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "");
    let (path, text) = (dir.path().join("a.md"), "I recieve a zorblat.\n");
    assert_eq!(
        open(&mut server, &path, "markdown", text),
        ["recieve", "zorblat"]
    );
    std::fs::create_dir_all(dir.path().join(".languagecheck")).unwrap();
    std::fs::write(
        dir.path().join(".languagecheck/dictionary.txt"),
        "zorblat\n",
    )
    .unwrap();
    assert_eq!(save(&mut server, &path, text), ["recieve"]);
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        format!("{HARPER_ALONE}exclude: ['a.md']\n"),
    )
    .unwrap();
    assert!(save(&mut server, &path, text).is_empty());
}

#[test]
fn the_clients_word_lists_go_with_the_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("own.txt"), "zorblat\n").unwrap();
    std::fs::write(dir.path().join("theirs.txt"), "quuxterm\n").unwrap();
    let mut server = serve(dir.path(), "dictionaries: { paths: [own.txt] }\n");
    let (path, text) = (dir.path().join("a.md"), "A zorblat and a quuxterm.\n");
    assert_eq!(open(&mut server, &path, "markdown", text), ["quuxterm"]);
    for (paths, left) in [
        (json!(["theirs.txt"]), &[][..]),
        (json!([]), &["quuxterm"][..]),
    ] {
        server.send(&json!({
            "jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": {
                "settings": { "langCheck": { "dictionaries": {
                    "bundled": true, "disabled": [], "paths": paths,
                }}},
            },
        }));
        assert_eq!(published(&server, &path, text), left);
    }
}

/// Sends `settings` as the ones the client has now.
fn configure(server: &mut Server, settings: &Value) {
    server.send(&json!({
        "jsonrpc": "2.0", "method": "workspace/didChangeConfiguration",
        "params": { "settings": settings },
    }));
}

/// The text of the next message the server shows.
fn shown(server: &Server) -> String {
    let messages = server.until(|m| m["method"] == "window/showMessage");
    messages.last().unwrap()["params"]["message"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_setting_of_the_wrong_kind_is_said_and_changes_none() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("theirs.txt"), "quuxterm\n").unwrap();
    let mut server = serve(dir.path(), "");
    let (path, text) = (dir.path().join("a.md"), "A zorblat and a quuxterm.\n");
    assert_eq!(
        open(&mut server, &path, "markdown", text),
        ["zorblat", "quuxterm"]
    );
    let theirs = json!({ "paths": ["theirs.txt"] });
    configure(
        &mut server,
        &json!({ "langCheck": { "dictionaries": theirs } }),
    );
    assert_eq!(published(&server, &path, text), ["zorblat"]);
    configure(
        &mut server,
        &json!({ "langCheck": { "dictionaries": theirs, "engines": { "vale": "yes" } } }),
    );
    let said = shown(&server);
    assert!(
        said.contains("langCheck.engines.vale: invalid type"),
        "{said}"
    );
    assert!(said.contains("the previous ones stay in use"), "{said}");
    // Once the word list was dropped here, with every other setting.
    assert_eq!(save(&mut server, &path, text), ["zorblat"]);
}

#[test]
fn a_setting_that_is_none_is_named_and_the_others_apply() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("theirs.txt"), "quuxterm\n").unwrap();
    let mut server = serve(dir.path(), "");
    let (path, text) = (dir.path().join("a.md"), "A zorblat and a quuxterm.\n");
    open(&mut server, &path, "markdown", text);
    configure(
        &mut server,
        &json!({
            "langCheck": {
                "dictionaries": { "paths": ["theirs.txt"] },
                "engines": { "harper": true, "languagetol": true },
            },
            "otherServer": { "anything": 1 },
        }),
    );
    assert_eq!(
        shown(&server),
        "These settings are not known and do nothing: langCheck.engines.languagetol"
    );
    assert_eq!(published(&server, &path, text), ["zorblat"]);
}

#[test]
fn a_client_may_name_the_workspace_by_its_folders_alone() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        format!("{HARPER_ALONE}exclude: ['a.md']\n"),
    )
    .unwrap();
    let mut server = Server::start();
    server.send(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "processId": null, "rootUri": null, "capabilities": {},
            "workspaceFolders": [{ "uri": file_uri(dir.path()), "name": "here" }],
        }}),
    );
    server.until(|m| m["id"] == 1);
    server.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    let path = dir.path().join("a.md");
    assert!(open(&mut server, &path, "markdown", "I recieve it.\n").is_empty());
}

#[test]
fn a_file_the_config_excludes_has_no_findings() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "exclude: ['a.md']\n");
    let text = "I recieve it.\n";
    assert!(open(&mut server, &dir.path().join("a.md"), "markdown", text).is_empty());
    let other = open(&mut server, &dir.path().join("b.md"), "markdown", text);
    assert_eq!(other, ["recieve"]);
}

#[test]
fn a_file_is_read_with_the_schema_for_its_extension() {
    let dir = tempfile::tempdir().unwrap();
    let schemas = dir.path().join(".langcheck/schemas");
    std::fs::create_dir_all(&schemas).unwrap();
    std::fs::write(
        schemas.join("notes.yaml"),
        "name: notes\nextensions: [notes]\nprose_patterns:\n  - pattern: '^SAY '\n",
    )
    .unwrap();
    let mut server = serve(dir.path(), "");
    let text = "SAY we recieve it.\nRUN seperate thing.\n";
    let found = open(&mut server, &dir.path().join("a.notes"), "plaintext", text);
    assert_eq!(found, ["recieve"]);
}

#[test]
fn neovims_filetypes_are_read_as_the_languages_they_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "");
    for (name, filetype, text) in [
        ("a.tex", "tex", "We recieve it.\n% a seperate thing\n"),
        ("b.tex", "plaintex", "We recieve it.\n% a seperate thing\n"),
        ("a.rst", "rst", "We recieve it.\n\n.. a seperate thing\n"),
        (
            "a.bib",
            "bib",
            "@article{seperate,\n  title = {We recieve it},\n  file = {seperate thing}\n}\n",
        ),
        (
            "a.Rnw",
            "rnoweb",
            "We recieve it.\n\n<<a>>=\nx <- \"seperate thing\"\n@\n",
        ),
    ] {
        let found = open(&mut server, &dir.path().join(name), filetype, text);
        assert_eq!(found, ["recieve"], "{filetype}");
    }
}

fn execute(server: &mut Server, command: &str, argument: &Value) {
    server.send(
        &json!({"jsonrpc": "2.0", "id": 7, "method": "workspace/executeCommand", "params": {
            "command": command, "arguments": [argument],
        }}),
    );
}

#[test]
fn a_word_added_leaves_the_open_document() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "");
    let path = dir.path().join("a.md");
    let text = "The frobnicator works.\n";
    assert_eq!(open(&mut server, &path, "markdown", text), ["frobnicator"]);
    execute(
        &mut server,
        "langCheck.addDictionaryWord",
        &json!("frobnicator"),
    );
    assert!(published(&server, &path, text).is_empty());
}

#[test]
fn a_spell_language_from_the_editor_counts_as_one_from_the_config() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
    std::fs::write(
        dir.path().join(".languagecheck/dictionary.txt"),
        "frobnicator\n",
    )
    .unwrap();
    let mut server = serve(dir.path(), "  spell_language: de-DE\n");
    server.send(
        &json!({"jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": {
            "settings": {"langCheck": {"engines": {"spell_language": "en-US"}}},
        }}),
    );
    let text = "The frobnicators work, we recieve them.\n";
    let found = open(&mut server, &dir.path().join("a.md"), "markdown", text);
    assert_eq!(found, ["recieve"]);
}

#[test]
fn hunspell_is_switched_from_the_editor() {
    let dir = tempfile::tempdir().unwrap();
    let packs = dir.path().join("packs");
    std::fs::create_dir(&packs).unwrap();
    std::fs::write(packs.join("de_DE.aff"), "SET UTF-8\n").unwrap();
    std::fs::write(packs.join("de_DE.dic"), "4\nDas\nHaus\nist\nklein\n").unwrap();
    let mut server = serve(
        dir.path(),
        &format!(
            "  hunspell:\n    enabled: false\n    languages: [de]\n    search_paths: ['{}']\n  \
             spell_language: de-DE\n",
            packs.display()
        ),
    );
    let (path, text) = (dir.path().join("a.md"), "Das Hauss ist klein.\n");
    assert_eq!(open(&mut server, &path, "markdown", text), [] as [&str; 0]);
    for (enabled, found) in [(true, &["Hauss"][..]), (false, &[][..])] {
        server.send(
            &json!({"jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": {
                "settings": {"langCheck": {"engines": {"hunspell": enabled}}},
            }}),
        );
        assert_eq!(published(&server, &path, text), found);
    }
}

#[test]
fn a_document_over_the_size_limit_says_that_it_is_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "performance: { max_file_size: 20 }\n");
    let path = dir.path().join("a.md");
    let uri = file_uri(&path);
    let text = "I recieve it.\n\nI recieve it.\n";
    server.send(
        &json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": {
                "uri": uri, "languageId": "markdown", "version": 1, "text": text,
            },
        }}),
    );
    let messages = server.until(|m| m["params"]["uri"] == uri.as_str());
    let found = messages.last().unwrap()["params"]["diagnostics"].clone();
    let codes: Vec<_> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["code"])
        .collect();
    assert_eq!(codes, ["languagecheck.file-too-large"]);
}

#[test]
fn a_burst_of_edits_is_checked_once_when_it_pauses() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "performance: { debounce_ms: 1000 }\n");
    let path = dir.path().join("a.md");
    assert!(open(&mut server, &path, "markdown", "Fine.\n").is_empty());
    for (version, text) in [
        (2, "I recieve.\n"),
        (3, "A sentnce.\n"),
        (4, "It is seperate.\n"),
    ] {
        server.send(
            &json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
                "textDocument": { "uri": file_uri(&path), "version": version },
                "contentChanges": [{ "text": text }],
            }}),
        );
    }
    // The first answer is for the last text.
    assert_eq!(published(&server, &path, "It is seperate.\n"), ["seperate"]);
}

#[test]
fn a_file_is_read_as_the_language_the_config_maps_it_to() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "languages: { extensions: { typst: [note] } }\n");
    let text = "#let recieve = 1\n\nThis is seperate.\n";
    let found = open(&mut server, &dir.path().join("a.note"), "text", text);
    assert_eq!(found, ["seperate"]);
}

#[test]
fn a_directive_that_does_nothing_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = serve(dir.path(), "");
    let path = dir.path().join("a.md");
    let uri = file_uri(&path);
    let text = "<!-- lang-check-disabled -->\n\nThis is fine.\n";
    server.send(
        &json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": {
                "uri": uri, "languageId": "markdown", "version": 1, "text": text,
            },
        }}),
    );
    let messages = server.until(|m| m["params"]["uri"] == uri.as_str());
    let found = &messages.last().unwrap()["params"]["diagnostics"];
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found[0]["code"], "languagecheck.bad-directive");
    let range = json!({"start": {"line": 0, "character": 5}, "end": {"line": 0, "character": 24}});
    assert_eq!(found[0]["range"], range);
}

/// The findings the server publishes next for `path`, as they are sent.
fn published_findings(server: &Server, path: &Path) -> Vec<Value> {
    let uri = file_uri(path);
    let messages = server.until(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri.as_str()
    });
    messages.last().unwrap()["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .clone()
}

fn send_open(server: &mut Server, path: &Path, text: &str) -> Vec<Value> {
    server.send(
        &json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": {
                "uri": file_uri(path), "languageId": "markdown", "version": 1, "text": text,
            },
        }}),
    );
    published_findings(server, path)
}

/// The actions offered on `finding`.
fn actions(server: &mut Server, id: u64, path: &Path, finding: &Value) -> Vec<Value> {
    server.send(
        &json!({"jsonrpc": "2.0", "id": id, "method": "textDocument/codeAction", "params": {
            "textDocument": { "uri": file_uri(path) },
            "range": finding["range"],
            "context": { "diagnostics": [finding] },
        }}),
    );
    let messages = server.until(|m| m["id"] == id);
    messages.last().unwrap()["result"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn a_finding_can_be_ignored_and_stays_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.md");
    let mut server = serve(dir.path(), "");
    // Positions count UTF-16 units and the core counts bytes.
    let text = "At the café we recieve mail and teh parcels.\n";
    let found = send_open(&mut server, &path, text);
    let offered = actions(&mut server, 7, &path, &found[0]);
    let ignore = offered
        .iter()
        .find(|a| a["title"] == "Ignore this issue")
        .expect("an action to ignore it");
    server.send(
        &json!({"jsonrpc": "2.0", "id": 8, "method": "workspace/executeCommand", "params": {
            "command": ignore["command"]["command"],
            "arguments": ignore["command"]["arguments"],
        }}),
    );
    assert_eq!(published(&server, &path, text), ["teh"]);

    // The fix beside it, made in the editor.
    let text = "At the café we recieve mail and the parcels.\n";
    server.send(
        &json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
            "textDocument": { "uri": file_uri(&path), "version": 2 },
            "contentChanges": [{ "text": text }],
        }}),
    );
    assert_eq!(published_findings(&server, &path), [] as [Value; 0]);

    let mut server = serve(dir.path(), "");
    assert_eq!(send_open(&mut server, &path, text), [] as [Value; 0]);
}

#[test]
fn an_action_that_inserts_leaves_the_word_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.md");
    let mut server = serve(dir.path(), "");
    let found = send_open(&mut server, &path, "However we went to the shop.\n");
    let offered = actions(&mut server, 7, &path, &found[0]);
    assert_eq!(offered[0]["title"], "Insert \",\"");
    let edit = &offered[0]["edit"]["changes"][file_uri(&path)][0];
    let end = json!({ "line": 0, "character": 7 });
    assert_eq!(edit["newText"], ",");
    assert_eq!(edit["range"], json!({ "start": end, "end": end }));
}

#[test]
fn an_unreadable_list_of_ignored_findings_is_said() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
    std::fs::write(dir.path().join(".languagecheck/ignores.json"), "{").unwrap();
    let server = serve(dir.path(), "");
    let messages = server.until(|m| m["method"] == "window/showMessage");
    let said = messages.last().unwrap()["params"]["message"].to_string();
    assert!(
        said.contains("Could not read the ignored findings"),
        "{said}"
    );
}
