//! The server's framing, spoken to the real binary over its stdio.
//!
//! What the editor relies on when something arrives that is not a proper
//! request: an undecodable one is answered under its own id, so the editor
//! fails that request at once, and a length no request could have ends the
//! process, so the editor starts a fresh one instead of waiting on a stream
//! that is out of step. And a second server on a workspace whose index is
//! taken says so, and by which process, rather than failing Initialize.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use lang_check::checker::{
    CheckRequest, InitializeRequest, InitializeResponse, MetadataRequest, Request, Response,
    request, response,
};
use prost::Message;

fn server() -> Child {
    Command::new(env!("CARGO_BIN_EXE_language-check-server"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the server binary runs")
}

fn send_frame(child: &mut Child, body: &[u8]) {
    let stdin = child.stdin.as_mut().expect("stdin");
    let length = u32::try_from(body.len()).expect("a small frame");
    stdin
        .write_all(&length.to_be_bytes())
        .expect("write length");
    stdin.write_all(body).expect("write body");
    stdin.flush().expect("flush");
}

fn read_response(child: &mut Child) -> Response {
    let stdout = child.stdout.as_mut().expect("stdout");
    let mut length = [0u8; 4];
    stdout.read_exact(&mut length).expect("a response header");
    let mut body = vec![0u8; u32::from_be_bytes(length) as usize];
    stdout.read_exact(&mut body).expect("a response body");
    Response::decode(body.as_slice()).expect("a decodable response")
}

#[test]
fn a_well_formed_request_is_answered() {
    let mut child = server();
    let request = Request {
        id: 7,
        payload: Some(request::Payload::GetMetadata(MetadataRequest {})),
    };
    send_frame(&mut child, &request.encode_to_vec());
    let response = read_response(&mut child);
    assert_eq!(response.id, 7);
    assert!(matches!(
        response.payload,
        Some(response::Payload::GetMetadata(_))
    ));
    child.kill().ok();
}

#[test]
fn the_server_says_its_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_language-check-server"))
        .arg("--version")
        .output()
        .expect("the server runs");
    let said = String::from_utf8(output.stdout).unwrap();
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(said.trim(), format!("language-check-server {version}"));
}

#[test]
fn an_editor_learns_of_the_extensions_the_config_maps() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "languages: {extensions: {typst: [note]}}\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let request = request::Payload::GetMetadata(MetadataRequest {});
    let Some(response::Payload::GetMetadata(answer)) = ask(&mut child, 5, request).payload else {
        panic!("no metadata");
    };
    assert_eq!(answer.schema_extensions, ["note"]);
    // `#let` is code in Typst and text in Markdown.
    let text = "#let recieve = 1\n\nThis is seperate.\n";
    let path = dir.path().join("a.note");
    let answer = check(&mut child, 6, text, None, path.to_str());
    child.kill().ok();
    let found: Vec<_> = answer
        .diagnostics
        .iter()
        .map(|d| &text[d.start_byte as usize..d.end_byte as usize])
        .collect();
    assert_eq!(found, ["seperate"]);
}

#[test]
fn an_undecodable_request_is_answered_under_its_own_id() {
    let mut child = server();
    let mut body = Request {
        id: 300,
        payload: None,
    }
    .encode_to_vec();
    // A field that claims more bytes than follow.
    body.extend_from_slice(&[0x12, 0x7f, 0x01]);
    send_frame(&mut child, &body);
    let response = read_response(&mut child);
    assert_eq!(
        response.id, 300,
        "filed under 0, the editor waits out its timeout"
    );
    assert!(matches!(
        response.payload,
        Some(response::Payload::Error(_))
    ));
    child.kill().ok();
}

#[test]
fn a_length_no_request_could_have_ends_the_process() {
    let mut child = server();
    // "2026" read as a length, as a stray line on the wrong stream would be.
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(b"2026-09-23 not a frame\n")
        .expect("write");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().expect("wait") {
            assert!(!status.success(), "exited, but claimed success");
            return;
        }
        assert!(
            Instant::now() < deadline,
            "still waiting for 842 MB that will never come"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn initialize(
    child: &mut Child,
    root: &std::path::Path,
    db: &std::path::Path,
) -> InitializeResponse {
    let request = Request {
        id: 1,
        payload: Some(request::Payload::Initialize(InitializeRequest {
            workspace_root: root.to_string_lossy().into_owned(),
            db_path: Some(db.to_string_lossy().into_owned()),
            ..Default::default()
        })),
    };
    send_frame(child, &request.encode_to_vec());
    match read_response(child).payload {
        Some(response::Payload::Initialize(answer)) => answer,
        other => panic!("Initialize answered {other:?}"),
    }
}

#[test]
fn a_second_server_on_a_workspace_names_the_first() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("index.redb");
    let mut first = server();
    let mut second = server();

    let first_answer = initialize(&mut first, dir.path(), &db);
    assert_eq!(first_answer.warnings, Vec::<String>::new());
    assert_eq!(first_answer.other_server, None);
    let first_pid = first.id();
    assert_eq!(
        first_answer.this_server.expect("names itself").pid,
        first_pid
    );

    let second_answer = initialize(&mut second, dir.path(), &db);
    let other = second_answer
        .other_server
        .expect("names the server holding the index");
    assert_eq!(other.pid, first_pid);
    assert!(
        !other.executable.is_empty(),
        "the path is what tells two copies apart"
    );
    assert_eq!(
        second_answer.this_server.expect("names itself").pid,
        second.id()
    );
    assert_eq!(
        second_answer.warnings.len(),
        1,
        "{:?}",
        second_answer.warnings
    );
    assert!(second_answer.warnings[0].contains(&first_pid.to_string()));

    first.kill().ok();
    second.kill().ok();
}

#[test]
fn a_server_initialized_twice_does_not_mistake_itself_for_another() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("index.redb");
    let mut child = server();
    initialize(&mut child, dir.path(), &db);
    let again = initialize(&mut child, dir.path(), &db);
    assert_eq!(again.warnings, Vec::<String>::new());
    assert_eq!(again.other_server, None);
    child.kill().ok();
}

fn send_initialize(child: &mut Child, id: u64, root: &std::path::Path, db: &std::path::Path) {
    let request = Request {
        id,
        payload: Some(request::Payload::Initialize(InitializeRequest {
            workspace_root: root.to_string_lossy().into_owned(),
            db_path: Some(db.to_string_lossy().into_owned()),
            ..Default::default()
        })),
    };
    send_frame(child, &request.encode_to_vec());
}

#[test]
fn an_initialize_sent_during_another_does_not_mistake_the_server_for_another() {
    // An editor re-initializes on each config write, so two writes close
    // together send the second Initialize while the first is still loading.
    // Handled at once, the second found the index open in the first and named
    // its own process as the other server; seen in the scope e2e with the
    // second request 11 ms behind the first.
    //
    // On disk, not in /tmp: the window is the index's first commit, and on a
    // tmpfs its fsync is free and the window all but closes.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("tempdir");
    let db = dir.path().join("index.redb");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines:\n  harper: true\n  spell_language: \"en-US\"\n",
    )
    .expect("write config");
    let mut child = server();
    initialize(&mut child, dir.path(), &db);

    // The gap sweeps the whole of the first Initialize (about 50 ms).
    for round in 0..80 {
        let id = 100 + round * 2;
        send_initialize(&mut child, id, dir.path(), &db);
        std::thread::sleep(Duration::from_micros(750 * round));
        send_initialize(&mut child, id + 1, dir.path(), &db);
        for _ in 0..2 {
            let response = read_response(&mut child);
            let Some(response::Payload::Initialize(answer)) = response.payload else {
                panic!("Initialize {} answered {:?}", response.id, response.payload);
            };
            assert_eq!(
                (answer.other_server, answer.warnings),
                (None, Vec::<String>::new()),
                "Initialize {} (gap {} us) took its own server for another",
                response.id,
                750 * round,
            );
        }
    }
    child.kill().ok();
}

/// Every response the server writes, read on a thread of its own so a test
/// can wait for one with a deadline instead of hanging with the server.
fn responses(child: &mut Child) -> std::sync::mpsc::Receiver<Response> {
    let mut stdout = child.stdout.take().expect("stdout");
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let mut length = [0u8; 4];
            if stdout.read_exact(&mut length).is_err() {
                return;
            }
            let mut body = vec![0u8; u32::from_be_bytes(length) as usize];
            if stdout.read_exact(&mut body).is_err() {
                return;
            }
            let response = Response::decode(body.as_slice()).expect("a decodable response");
            if sender.send(response).is_err() {
                return;
            }
        }
    });
    receiver
}

#[test]
fn a_check_after_overlapping_initializes_is_answered() {
    // In the scope e2e, two Initializes 11 ms apart were followed by checks
    // that the core never answered: the next Initialize then waited forever
    // for the engines, and the editor saw a file that was never checked again.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("tempdir");
    let db = dir.path().join("index.redb");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines:\n  harper: true\n  spell_language: \"en-US\"\n",
    )
    .expect("write config");
    let notes = dir.path().join("notes.md");
    let text = "# Notes\n\nThis sentense has a mistake.\n";
    std::fs::write(&notes, text).expect("write notes");
    let mut child = server();
    let answers = responses(&mut child);
    let deadline = Duration::from_secs(30);

    for round in 0..80 {
        let id = 1000 + round * 4;
        send_initialize(&mut child, id, dir.path(), &db);
        std::thread::sleep(Duration::from_micros(750 * round));
        send_initialize(&mut child, id + 1, dir.path(), &db);
        for (offset, path) in [(2, &notes), (3, &notes)] {
            let request = Request {
                id: id + offset,
                payload: Some(request::Payload::CheckProse(CheckRequest {
                    text: text.to_owned(),
                    language_id: "markdown".to_owned(),
                    file_path: Some(path.to_string_lossy().into_owned()),
                    ..Default::default()
                })),
            };
            send_frame(&mut child, &request.encode_to_vec());
        }
        for _ in 0..4 {
            let response = answers.recv_timeout(deadline).unwrap_or_else(|_| {
                child.kill().ok();
                panic!(
                    "round {round} (gap {} us): the core stopped answering",
                    750 * round
                )
            });
            assert!(
                !matches!(response.payload, Some(response::Payload::Error(_))),
                "{response:?}"
            );
        }
    }
    child.kill().ok();
}

#[test]
fn an_unreadable_index_is_replaced_and_said_so() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("index.redb");
    std::fs::write(&db, b"not a database".repeat(200)).expect("write");
    let mut child = server();
    let answer = initialize(&mut child, dir.path(), &db);
    assert_eq!(answer.warnings.len(), 1, "{:?}", answer.warnings);
    assert!(
        answer.warnings[0].contains("unreadable")
            || answer.warnings[0].contains("could not be read")
    );
    child.kill().ok();
}

/// Checks that overlap are each answered. Requests are handled concurrently,
/// and two checks once took the same two locks in opposite orders (the
/// fingerprint: dictionary, then ignores; the suppression pass: ignores,
/// then dictionary), so a pair that met in the middle deadlocked, and every
/// request after them waited behind it. Two browser tabs on one project,
/// or fast typing in VS Code, send exactly such checks.
#[test]
fn overlapping_checks_are_all_answered() {
    const CHECKS: u64 = 32;
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    for id in 0..CHECKS {
        let request = Request {
            id: 100 + id,
            payload: Some(request::Payload::CheckProse(
                lang_check::checker::CheckRequest {
                    text: format!("Teh {id} recieve it, seperately."),
                    language_id: "markdown".into(),
                    ..Default::default()
                },
            )),
        };
        send_frame(&mut child, &request.encode_to_vec());
    }
    // Read on a thread, so a hung server fails the test instead of hanging it.
    let mut stdout = child.stdout.take().expect("stdout");
    let (answers, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..CHECKS {
            let mut length = [0u8; 4];
            if stdout.read_exact(&mut length).is_err() {
                return;
            }
            let mut body = vec![0u8; u32::from_be_bytes(length) as usize];
            if stdout.read_exact(&mut body).is_err() {
                return;
            }
            let response = Response::decode(body.as_slice()).expect("a decodable response");
            if answers.send(response.id).is_err() {
                return;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut ids = Vec::new();
    while ids.len() < CHECKS as usize {
        let left = deadline.saturating_duration_since(Instant::now());
        match received.recv_timeout(left) {
            Ok(id) => ids.push(id),
            Err(_) => break,
        }
    }
    child.kill().ok();
    ids.sort_unstable();
    assert_eq!(
        ids,
        (100..100 + CHECKS).collect::<Vec<_>>(),
        "checks left unanswered"
    );
}

/// One request's answer, sent and read in turn.
fn ask(child: &mut Child, id: u64, payload: request::Payload) -> Response {
    send_frame(
        child,
        &Request {
            id,
            payload: Some(payload),
        }
        .encode_to_vec(),
    );
    let response = read_response(child);
    assert_eq!(response.id, id);
    response
}

/// The browser extension's config page reads and writes the workspace
/// config through the core: by file name, never a path, the first config
/// name present taken as it is, a new one created as .languagecheck.yaml.
#[test]
fn the_config_is_read_and_written_by_name() {
    use lang_check::checker::{ReadConfigRequest, WriteConfigRequest};
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let read = |child: &mut Child, id| match ask(
        child,
        id,
        request::Payload::ReadConfig(ReadConfigRequest {}),
    )
    .payload
    {
        Some(response::Payload::ReadConfig(answer)) => answer,
        other => panic!("ReadConfig answered {other:?}"),
    };
    let none = read(&mut child, 2);
    assert!(!none.exists);
    assert_eq!(
        (none.file_name.as_str(), none.text.as_str()),
        (".languagecheck.yaml", "")
    );

    let written = ask(
        &mut child,
        3,
        request::Payload::WriteConfig(WriteConfigRequest {
            text: "engines:\n  harper: false\n".into(),
        }),
    );
    assert!(matches!(written.payload, Some(response::Payload::Ok(_))));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".languagecheck.yaml")).expect("written"),
        "engines:\n  harper: false\n"
    );
    let back = read(&mut child, 4);
    assert!(back.exists);
    assert_eq!(back.text, "engines:\n  harper: false\n");
    // No staging file is left behind.
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .expect("dir")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with(".languagecheck"))
        .collect();
    assert_eq!(names, vec![".languagecheck.yaml".to_owned()]);

    let too_long = ask(
        &mut child,
        5,
        request::Payload::WriteConfig(WriteConfigRequest {
            text: "#".repeat(lang_check::config::Config::MAX_TEXT_BYTES + 1),
        }),
    );
    assert!(matches!(
        too_long.payload,
        Some(response::Payload::Error(_))
    ));
    child.kill().ok();

    // A .yml in force is the one read and written.
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(".languagecheck.yml"), "engines: {}\n").expect("seed");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    assert_eq!(read(&mut child, 2).file_name, ".languagecheck.yml");
    ask(
        &mut child,
        3,
        request::Payload::WriteConfig(WriteConfigRequest {
            text: "names:\n  enabled: true\n".into(),
        }),
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".languagecheck.yml")).expect("yml"),
        "names:\n  enabled: true\n"
    );
    assert!(!dir.path().join(".languagecheck.yaml").exists());
    child.kill().ok();
}

/// The server's resident memory, from /proc (Linux only).
#[cfg(target_os = "linux")]
fn rss_kib(child: &Child) -> u64 {
    let status =
        std::fs::read_to_string(format!("/proc/{}/status", child.id())).expect("proc status");
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        .expect("VmRSS")
}

/// Checks `count` texts in turn, each answered before the next is sent.
#[cfg(target_os = "linux")]
fn check_many(child: &mut Child, first_id: u64, count: u64) {
    for id in first_id..first_id + count {
        let request = Request {
            id,
            payload: Some(request::Payload::CheckProse(
                lang_check::checker::CheckRequest {
                    // A different text each time, so nothing is answered from a store.
                    text: format!(
                        "Paragraph {id}: teh weather was fine and we recieve {id} letters, seperately."
                    ),
                    language_id: "markdown".into(),
                    ..Default::default()
                },
            )),
        };
        send_frame(child, &request.encode_to_vec());
        assert_eq!(read_response(child).id, id);
    }
}

/// A server that checks all day holds what checking needs, not what every
/// check made. Its resident memory climbs for a long time while bounded
/// caches (the result cache, Harper's 10 000-entry LRUs) and the allocator
/// fill -- measured 2026-10-07, debug build, a different text per check:
/// 315 MiB after 5k checks, 406 MiB after 65k, then 408 MiB from 75k to
/// 100k. So the test runs past the plateau and allows 8 MiB over the last
/// 25 000 checks, where a leak of even 400 bytes a check exceeds it.
///
/// About seven minutes in a debug build, so not in the default run:
/// `cargo test --test server_protocol -- --ignored checking_for_long`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "long: about seven minutes; run on demand with --ignored"]
fn checking_for_long_does_not_grow_the_server() {
    const ALLOWANCE_KIB: u64 = 8 * 1024;
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    check_many(&mut child, 1_000_000, 75_000);
    let settled = rss_kib(&child);
    check_many(&mut child, 2_000_000, 25_000);
    let after = rss_kib(&child);
    child.kill().ok();
    eprintln!("server RSS: {settled} KiB after 75k checks, {after} KiB after 25k more");
    assert!(
        after <= settled + ALLOWANCE_KIB,
        "server grew from {settled} KiB to {after} KiB over the last 25k checks"
    );
}

/// One check, answered in turn; `window` and `file_path` as the editor sends them.
fn check(
    child: &mut Child,
    id: u64,
    text: &str,
    window: Option<(u32, u32)>,
    file_path: Option<&str>,
) -> lang_check::checker::CheckResponse {
    let request = Request {
        id,
        payload: Some(request::Payload::CheckProse(
            lang_check::checker::CheckRequest {
                text: text.into(),
                language_id: "markdown".into(),
                file_path: file_path.map(Into::into),
                window: window.map(|(start_byte, end_byte)| lang_check::checker::ByteWindow {
                    start_byte,
                    end_byte,
                }),
                ..Default::default()
            },
        )),
    };
    send_frame(child, &request.encode_to_vec());
    let response = read_response(child);
    assert_eq!(response.id, id);
    match response.payload {
        Some(response::Payload::CheckProse(answer)) => answer,
        other => panic!("CheckProse answered {other:?}"),
    }
}

/// What a finding is, for comparing answers: where, and which rule.
fn findings(answer: &lang_check::checker::CheckResponse) -> Vec<(u32, u32, String)> {
    let mut found: Vec<_> = answer
        .diagnostics
        .iter()
        .map(|d| (d.start_byte, d.end_byte, d.rule_id.clone()))
        .collect();
    found.sort();
    found
}

const PARAGRAPHS: &str = "Teh first paragraph is here.\n\nAnother one, and I recieve it.\n\nA third, written seperately.\n\nThe last is fine.\n";

/// A long document's first check, a window at a time: the windows of any
/// tiling add up to the whole check, each describes every range, and a
/// window that owns no range finds nothing.
#[test]
fn the_windows_of_a_tiling_add_up_to_the_whole_check() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let whole = check(&mut child, 10, PARAGRAPHS, None, None);
    assert_eq!(whole.window, None, "a whole check says it was one");
    let expected = findings(&whole);
    assert!(
        expected.len() >= 3,
        "the fixture has three misspellings: {expected:?}"
    );
    let length = u32::try_from(PARAGRAPHS.len()).expect("short");
    let mut id = 11;
    for width in [1, 7, 30, 31, 64, length] {
        let mut together = Vec::new();
        let mut start = 0;
        while start < length {
            let end = (start + width).min(length);
            let answer = check(&mut child, id, PARAGRAPHS, Some((start, end)), None);
            id += 1;
            // Echoed: the client tells a windowed answer from an older
            // core's whole one by it.
            assert_eq!(
                answer.window.map(|w| (w.start_byte, w.end_byte)),
                Some((start, end))
            );
            let ranges = answer
                .extraction
                .as_ref()
                .map_or(0, |e| e.prose_ranges.len());
            assert_eq!(
                ranges,
                whole
                    .extraction
                    .as_ref()
                    .map_or(0, |e| e.prose_ranges.len()),
                "a window describes every range"
            );
            together.extend(findings(&answer));
            start = end;
        }
        together.sort();
        assert_eq!(together, expected, "windows of {width} bytes");
    }
    // Past the text: owns nothing.
    assert_eq!(
        findings(&check(
            &mut child,
            id,
            PARAGRAPHS,
            Some((length, length + 100)),
            None
        )),
        Vec::new()
    );
    // Backwards: owns nothing either.
    assert_eq!(
        findings(&check(&mut child, id + 1, PARAGRAPHS, Some((20, 5)), None)),
        Vec::new()
    );
    child.kill().ok();
}

/// Window edges that fall inside a character (UTF-8 runs of two to four
/// bytes) change nothing: ranges start on characters, and are owned by
/// their start.
#[test]
fn a_file_over_the_size_limit_says_so_once_however_it_is_asked_for() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines: {harper: true}\nperformance: {max_file_size: 50}\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let said = [(0, 28, "languagecheck.file-too-large".to_string())];
    let whole = check(&mut child, 10, PARAGRAPHS, None, None);
    assert_eq!(findings(&whole), said);
    let first = check(&mut child, 11, PARAGRAPHS, Some((0, 40)), None);
    assert_eq!(findings(&first), said);
    let second = check(&mut child, 12, PARAGRAPHS, Some((40, 200)), None);
    assert_eq!(findings(&second), []);
    child.kill().ok();
}

#[test]
fn windows_cutting_through_characters_still_add_up() {
    const TEXT: &str = "Teh café ☕ opens at nine.\n\nI recieve 😀 the naïve résumé.\n\n日本語の文。 Then seperately, teh end.\n";
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let expected = findings(&check(&mut child, 10, TEXT, None, None));
    assert!(expected.len() >= 3, "{expected:?}");
    let length = u32::try_from(TEXT.len()).expect("short");
    let mut id = 11;
    for width in [1, 2, 3, 5, 13] {
        let mut together = Vec::new();
        let mut start = 0;
        while start < length {
            let end = (start + width).min(length);
            together.extend(findings(&check(
                &mut child,
                id,
                TEXT,
                Some((start, end)),
                None,
            )));
            id += 1;
            start = end;
        }
        together.sort();
        assert_eq!(together, expected, "windows of {width} bytes");
    }
    child.kill().ok();
}

/// A window's answer is not the file's: it is not stored as the file's
/// result, so the whole check after it runs and finds everything.
#[test]
fn a_windowed_check_is_not_stored_as_the_files_result() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let file = dir.path().join("doc.md");
    let file = file.to_str().expect("utf-8 path");
    let first = check(&mut child, 10, PARAGRAPHS, Some((0, 10)), Some(file));
    assert_eq!(
        findings(&first).len(),
        1,
        "only the first paragraph's: {:?}",
        findings(&first)
    );
    let whole = check(&mut child, 11, PARAGRAPHS, None, Some(file));
    assert!(!whole.served_from_cache);
    assert!(findings(&whole).len() >= 3);
    // And the whole answer, stored now, is not served for a window either.
    let again = check(&mut child, 12, PARAGRAPHS, Some((0, 10)), Some(file));
    assert!(!again.served_from_cache);
    assert_eq!(findings(&again), findings(&first));
    child.kill().ok();
}

/// A provider that fails on one passage is healthy, having answered for the others.
/// Stored, the answer without that passage would be served and it not asked again.
#[cfg(unix)]
#[test]
fn a_result_an_engine_failed_on_in_part_is_not_stored() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines:\n  harper: true\n  external:\n    - name: picky\n      command: /bin/sh\n      \
         args: [-c, 'grep -q poison && exit 3; echo null']\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let file = dir.path().join("doc.md");
    let file = file.to_str().expect("utf-8 path");
    let mut from_cache = |id, text: &str| {
        check(&mut child, id, text, None, Some(file));
        check(&mut child, id + 1, text, None, Some(file)).served_from_cache
    };
    assert!(!from_cache(10, "A good day.\n\nThe poison is here.\n"));
    assert!(from_cache(20, "A good day.\n\nThe garden is here.\n"));
    child.kill().ok();
}

/// What a host page's own spellchecker marked, as the web client sends it.
fn foreign(text: &str, word: &str) -> lang_check::checker::ForeignFinding {
    let start = text.find(word).expect("the word is in the text");
    lang_check::checker::ForeignFinding {
        checker: "typst".into(),
        rule: "misspelling".into(),
        category: lang_check::checker::ForeignCategory::Spelling as i32,
        start_byte: u32::try_from(start).expect("small"),
        end_byte: u32::try_from(start + word.len()).expect("small"),
        message: format!("the word \"{word}\" seems to be misspelled"),
        language: "en".into(),
    }
}

/// A check carrying foreign findings; `window` and `file_path` as in [`check`].
fn check_foreign(
    child: &mut Child,
    id: u64,
    text: &str,
    window: Option<(u32, u32)>,
    file_path: Option<&str>,
    foreign: Vec<lang_check::checker::ForeignFinding>,
) -> lang_check::checker::CheckResponse {
    let request = request::Payload::CheckProse(lang_check::checker::CheckRequest {
        text: text.into(),
        language_id: "markdown".into(),
        file_path: file_path.map(Into::into),
        window: window.map(|(start_byte, end_byte)| lang_check::checker::ByteWindow {
            start_byte,
            end_byte,
        }),
        foreign,
        ..Default::default()
    });
    match ask(child, id, request).payload {
        Some(response::Payload::CheckProse(answer)) => answer,
        other => panic!("CheckProse answered {other:?}"),
    }
}

/// The diagnostics over `word`'s first occurrence, by rule id.
fn rules_at(answer: &lang_check::checker::CheckResponse, text: &str, word: &str) -> Vec<String> {
    let start = u32::try_from(text.find(word).expect("the word is in the text")).expect("small");
    let mut rules: Vec<String> = answer
        .diagnostics
        .iter()
        .filter(|d| d.start_byte == start)
        .map(|d| d.rule_id.clone())
        .collect();
    rules.sort();
    rules
}

const FOREIGN_TEXT: &str =
    "I recieve teh parcel with `wrod` inside.\n\nA second paragraph about parcels.\n";

/// A host's spellchecker marking the word an engine marks too is one
/// diagnostic, the engine's; one it alone marks is drawn as its own; one in
/// code our extraction skips is dropped.
#[test]
fn foreign_findings_merge_with_the_engines_and_stand_where_they_alone_found_something() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let text = FOREIGN_TEXT;
    let answer = check_foreign(
        &mut child,
        10,
        text,
        None,
        None,
        vec![
            foreign(text, "teh"),
            foreign(text, "parcel"),
            foreign(text, "wrod"),
        ],
    );
    let teh = rules_at(&answer, text, "teh");
    assert_eq!(teh.len(), 1, "one diagnostic on teh: {teh:?}");
    assert!(teh[0].starts_with("harper"), "the engine's kept: {teh:?}");
    assert_eq!(rules_at(&answer, text, "parcel"), ["typst.misspelling"]);
    assert!(rules_at(&answer, text, "wrod").is_empty(), "inside code");

    // Without them, the same text answers as before.
    let plain = check(&mut child, 11, text, None, None);
    assert!(rules_at(&plain, text, "parcel").is_empty());
    child.kill().ok();
}

/// The dictionary applies to what a host found, as to what an engine found.
#[test]
fn a_dictionary_word_is_not_shown_from_a_foreign_checker_either() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let text = FOREIGN_TEXT;
    let add = request::Payload::AddDictionaryWord(lang_check::checker::AddDictionaryWordRequest {
        word: "parcel".into(),
    });
    ask(&mut child, 10, add);
    let answer = check_foreign(
        &mut child,
        11,
        text,
        None,
        None,
        vec![foreign(text, "parcel")],
    );
    assert!(
        rules_at(&answer, text, "parcel").is_empty(),
        "{:?}",
        findings(&answer)
    );
    child.kill().ok();
}

/// Foreign findings are not the engines' answer: the stored result does not
/// hold them, and a window takes only those in the ranges it owns.
#[test]
fn foreign_findings_are_never_stored_and_follow_the_window() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let file = dir.path().join("doc.md");
    let file = file.to_str().expect("utf-8 path");
    let text = FOREIGN_TEXT;
    let second = text.find("parcels").expect("second paragraph");
    let in_second = {
        let mut finding = foreign(text, "parcels");
        finding.start_byte = u32::try_from(second).expect("small");
        finding
    };

    let first = check_foreign(
        &mut child,
        10,
        text,
        None,
        Some(file),
        vec![foreign(text, "parcel"), in_second.clone()],
    );
    assert!(!first.served_from_cache);
    assert_eq!(rules_at(&first, text, "parcel"), ["typst.misspelling"]);
    let again = check(&mut child, 11, text, None, Some(file));
    assert!(again.served_from_cache, "the engines' answer was stored");
    assert!(
        again
            .diagnostics
            .iter()
            .all(|d| !d.rule_id.starts_with("typst.")),
        "and it holds none of the host's: {:?}",
        findings(&again)
    );

    // A window over the first paragraph only: the second one's is not its to show.
    let paragraph = text.find("A second").expect("second paragraph");
    let window = (0, u32::try_from(paragraph).expect("small"));
    let windowed = check_foreign(
        &mut child,
        12,
        text,
        Some(window),
        Some(file),
        vec![foreign(text, "parcel"), in_second],
    );
    assert_eq!(rules_at(&windowed, text, "parcel"), ["typst.misspelling"]);
    assert!(
        windowed
            .diagnostics
            .iter()
            .all(|d| d.start_byte as usize != second)
    );
    child.kill().ok();
}

/// Sends a site's dictionary as the web extension does.
fn send_site_dictionary(child: &mut Child, id: u64, source: &str, words: &[&str]) -> Response {
    let request = request::Payload::SiteDictionary(lang_check::checker::SiteDictionaryRequest {
        source: source.into(),
        words: words.iter().map(ToString::to_string).collect(),
    });
    ask(child, id, request)
}

const SITE_TEXT: &str = "Databricks and Vrije met Wrodle at the cafe.\n";

/// Whether the check of [`SITE_TEXT`] marks `word`.
fn marks(answer: &lang_check::checker::CheckResponse, word: &str) -> bool {
    !rules_at(answer, SITE_TEXT, word).is_empty()
}

/// A site's dictionary takes effect at once, survives a restart, and its
/// absence from the config means merged with LangCheck's own.
#[test]
fn a_sites_dictionary_is_used_at_once_and_kept() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let before = check(&mut child, 10, SITE_TEXT, None, None);
    assert!(
        marks(&before, "Vrije") && marks(&before, "Wrodle"),
        "{:?}",
        findings(&before)
    );

    let sent = send_site_dictionary(
        &mut child,
        11,
        "typst",
        &["Databricks", "Vrije", "New York"],
    );
    assert!(
        matches!(sent.payload, Some(response::Payload::Ok(_))),
        "{sent:?}"
    );
    let after = check(&mut child, 12, SITE_TEXT, None, None);
    assert!(
        !marks(&after, "Vrije") && marks(&after, "Wrodle"),
        "{:?}",
        findings(&after)
    );
    child.kill().ok();

    // A new server on the same workspace has it from the workspace.
    let mut restarted = server();
    initialize(&mut restarted, dir.path(), &dir.path().join("index.db"));
    assert!(!marks(
        &check(&mut restarted, 10, SITE_TEXT, None, None),
        "Vrije"
    ));
    restarted.kill().ok();
}

/// `dictionaries.site: ignore` leaves it out; `only` uses it instead of
/// LangCheck's dictionary.txt and refuses to add a word there.
#[test]
fn the_config_chooses_which_dictionaries_count() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join(".languagecheck")).unwrap();
    std::fs::write(dir.path().join(".languagecheck/dictionary.txt"), "wrodle\n").unwrap();

    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "dictionaries:\n  site: ignore\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    send_site_dictionary(&mut child, 10, "overleaf", &["Vrije"]);
    let ignored = check(&mut child, 11, SITE_TEXT, None, None);
    assert!(
        marks(&ignored, "Vrije") && !marks(&ignored, "Wrodle"),
        "{:?}",
        findings(&ignored)
    );
    child.kill().ok();

    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "dictionaries:\n  site: only\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let only = check(&mut child, 10, SITE_TEXT, None, None);
    assert!(
        !marks(&only, "Vrije") && marks(&only, "Wrodle"),
        "{:?}",
        findings(&only)
    );
    let add = ask(
        &mut child,
        11,
        request::Payload::AddDictionaryWord(lang_check::checker::AddDictionaryWordRequest {
            word: "Databricks".into(),
        }),
    );
    let Some(response::Payload::Error(refused)) = add.payload else {
        panic!("adding a word under `only` was accepted: {add:?}");
    };
    assert!(
        refused.message.contains("dictionaries.site"),
        "{}",
        refused.message
    );
    child.kill().ok();
}

#[test]
fn the_config_probe_reports_typst_names_that_match_no_call() {
    let mut child = server();
    let request = lang_check::checker::ProbeConfigRequest {
        text: "typst:\n  inline_functions: [\"#gls\"]\n  asides: [todo]\n".to_string(),
        ..Default::default()
    };
    let answer = ask(&mut child, 1, request::Payload::ProbeConfig(request));
    let Some(response::Payload::ProbeConfig(probe)) = answer.payload else {
        panic!("{:?}", answer.payload);
    };
    let issues: Vec<(&str, &str)> = probe
        .issues
        .iter()
        .map(|i| (i.key.as_str(), i.message.as_str()))
        .collect();
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert_eq!(issues[0].0, "typst.asides");
    assert_eq!(issues[1].0, "typst.inline_functions");
    assert!(issues[1].1.contains("Write \"gls\"."), "{issues:?}");
    child.kill().ok();
    child.wait().ok();
}

/// The config page sees what arrived.
#[test]
fn the_config_probe_reports_the_sites_dictionary() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let probe = |child: &mut Child, id| {
        let answer = ask(
            child,
            id,
            request::Payload::ProbeConfig(lang_check::checker::ProbeConfigRequest::default()),
        );
        let Some(response::Payload::ProbeConfig(probes)) = answer.payload else {
            panic!("{answer:?}");
        };
        probes
            .probes
            .into_iter()
            .find(|p| p.key == "dictionaries.site")
            .expect("a probe for dictionaries.site")
    };
    assert!(
        probe(&mut child, 10)
            .detail
            .starts_with("No site dictionary received yet")
    );
    send_site_dictionary(&mut child, 11, "overleaf", &["Vrije", "two words"]);
    let detail = probe(&mut child, 12).detail;
    assert!(
        detail.starts_with("Overleaf learned words: 1 word, received just now"),
        "{detail}"
    );
    assert!(detail.contains("1 entry left out"), "{detail}");
    child.kill().ok();
}

fn add_word(child: &mut Child, id: u64, word: &str) -> Response {
    ask(
        child,
        id,
        request::Payload::AddDictionaryWord(lang_check::checker::AddDictionaryWordRequest {
            word: word.into(),
        }),
    )
}

/// With `dictionaries.add_to: site`, "Add to dictionary" is answered with the
/// site to write to, applied at once, and settled by the site's next list.
#[test]
fn add_to_site_answers_with_the_site_to_write_to() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "dictionaries:\n  add_to: site\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));

    // No site has sent its dictionary: nothing to write to, and the reason says so.
    let Some(response::Payload::Error(nowhere)) = add_word(&mut child, 10, "Wrodle").payload else {
        panic!("added with no site dictionary");
    };
    assert!(
        nowhere.for_page && nowhere.message.contains("no site dictionary"),
        "{nowhere:?}"
    );

    send_site_dictionary(&mut child, 11, "typst", &["Vrije"]);
    let Some(response::Payload::SiteWrite(write)) = add_word(&mut child, 12, "Wrodle").payload
    else {
        panic!("not answered with a site write");
    };
    assert_eq!(
        (write.source.as_str(), write.word.as_str()),
        ("typst", "Wrodle")
    );
    assert!(
        !marks(&check(&mut child, 13, SITE_TEXT, None, None), "Wrodle"),
        "applied at once"
    );
    assert!(
        !std::fs::read_to_string(dir.path().join(".languagecheck/dictionary.txt"))
            .unwrap_or_default()
            .contains("wrodle"),
        "not written to LangCheck's own"
    );

    // The site's next list settles it: here the write did not land.
    send_site_dictionary(&mut child, 14, "typst", &["Vrije"]);
    assert!(marks(
        &check(&mut child, 15, SITE_TEXT, None, None),
        "Wrodle"
    ));
    child.kill().ok();
}

/// Adding to the site's dictionary while the config leaves it out would
/// change nothing, and is refused with the reason.
#[test]
fn add_to_site_is_refused_when_the_site_dictionary_is_ignored() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "dictionaries:\n  add_to: site\n  site: ignore\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    send_site_dictionary(&mut child, 10, "overleaf", &["Vrije"]);
    let Some(response::Payload::Error(refused)) = add_word(&mut child, 11, "Wrodle").payload else {
        panic!("added to an ignored site dictionary");
    };
    assert!(
        refused.for_page && refused.message.contains("dictionaries.site: ignore"),
        "{refused:?}"
    );
    child.kill().ok();
}

/// `dictionaries.add_to` naming a wordlist: "Add to dictionary" appends
/// there, the word counts at once, and a new server reads the file whether
/// or not `paths` lists it.
#[test]
fn add_to_a_wordlist_writes_there_and_reads_it_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "dictionaries:\n  add_to: terms/project.txt\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let added = add_word(&mut child, 10, "Wrodle");
    assert!(
        matches!(added.payload, Some(response::Payload::Ok(_))),
        "{added:?}"
    );
    assert!(!marks(
        &check(&mut child, 11, SITE_TEXT, None, None),
        "Wrodle"
    ));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("terms/project.txt")).unwrap(),
        "Wrodle\n"
    );
    assert!(
        !dir.path().join(".languagecheck/dictionary.txt").exists(),
        "not LangCheck's own"
    );
    child.kill().ok();

    let mut restarted = server();
    initialize(&mut restarted, dir.path(), &dir.path().join("index.db"));
    assert!(!marks(
        &check(&mut restarted, 10, SITE_TEXT, None, None),
        "Wrodle"
    ));
    restarted.kill().ok();
}

/// A site dictionary the workspace cannot keep is still used, and the page is
/// told, so it sends the list again on its next read rather than counting it
/// as kept (and a restart dropping it without a word).
#[cfg(unix)]
#[test]
fn a_site_dictionary_that_cannot_be_kept_is_used_and_reported() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let keep = dir.path().join(".languagecheck");
    std::fs::create_dir_all(&keep).unwrap();
    std::fs::set_permissions(&keep, std::fs::Permissions::from_mode(0o500)).unwrap();
    let answer = send_site_dictionary(&mut child, 10, "typst", &["Vrije"]);
    std::fs::set_permissions(&keep, std::fs::Permissions::from_mode(0o700)).unwrap();
    let Some(response::Payload::Error(error)) = answer.payload else {
        panic!("an unkept dictionary answered {answer:?}");
    };
    assert!(error.message.contains("could not be kept"), "{error:?}");
    assert!(
        !marks(&check(&mut child, 11, SITE_TEXT, None, None), "Vrije"),
        "used all the same"
    );
    child.kill().ok();
}

/// The editor's settings count for what the config leaves out, and an explicit `false`
/// there stands.
#[test]
fn the_config_beats_the_editor_on_names() {
    const TEXT: &str = "We met Rakesh Vohrabinder at the cafe.\n";
    let hides_the_name = |yaml: &str, enabled: bool, level: Option<&str>| {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(".languagecheck.yaml"), yaml).unwrap();
        let mut child = server();
        let request = request::Payload::Initialize(InitializeRequest {
            workspace_root: dir.path().to_string_lossy().into_owned(),
            db_path: Some(dir.path().join("index.db").to_string_lossy().into_owned()),
            detect_names: Some(enabled),
            names_aggressiveness: level.map(Into::into),
            ..Default::default()
        });
        ask(&mut child, 1, request);
        let answer = check(&mut child, 10, TEXT, None, None);
        child.kill().ok();
        rules_at(&answer, TEXT, "Vohrabinder").is_empty()
    };
    assert!(!hides_the_name("", false, None));
    assert!(hides_the_name("", true, Some("aggressive")));
    assert!(!hides_the_name("", true, Some("conservative")));
    assert!(!hides_the_name(
        "names: {enabled: false}\n",
        true,
        Some("aggressive")
    ));
    assert!(hides_the_name(
        "names: {aggressiveness: aggressive}\n",
        true,
        Some("conservative")
    ));
}

/// Indexes the workspace at `root`, and returns once the server says it is done.
fn index_workspace(root: &std::path::Path, db: &std::path::Path) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_language-check-server"))
        .env("RUST_LOG", "info")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the server binary runs");
    let request = request::Payload::Initialize(InitializeRequest {
        workspace_root: root.to_string_lossy().into_owned(),
        db_path: Some(db.to_string_lossy().into_owned()),
        index_on_open: Some(true),
        ..Default::default()
    });
    ask(&mut child, 1, request);
    let log = std::io::BufReader::new(child.stderr.take().expect("stderr"));
    let finished = std::io::BufRead::lines(log)
        .map_while(Result::ok)
        .any(|line| line.contains("Finished workspace indexing"));
    assert!(finished, "the server ended before it had indexed");
    child.kill().ok();
    child.wait().ok();
}

/// What indexing stores is what the engines said: the dictionary filters it on
/// the way out, so a word taken off the list is reported again.
#[test]
fn an_indexed_result_is_filtered_when_shown_not_when_stored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("a real path");
    let db = root.join("index.db");
    let text = "We met Wrodle at the cafe.\n";
    let file = root.join("doc.md");
    std::fs::write(&file, text).unwrap();
    std::fs::create_dir(root.join(".languagecheck")).unwrap();
    std::fs::write(root.join(".languagecheck/dictionary.txt"), "wrodle\n").unwrap();
    index_workspace(&root, &db);

    std::fs::write(root.join(".languagecheck/dictionary.txt"), "").unwrap();
    let mut child = server();
    initialize(&mut child, &root, &db);
    let answer = check(&mut child, 10, text, None, file.to_str());
    assert!(answer.served_from_cache, "the indexed result was stored");
    assert!(
        !rules_at(&answer, text, "Wrodle").is_empty(),
        "{:?}",
        findings(&answer)
    );
    child.kill().ok();
}

/// Harper alone answers in the background where LanguageTool is configured too, and that
/// is not the answer the user asked for. Nothing may be stored from it.
#[test]
fn an_index_holds_no_answer_the_configured_engines_did_not_give() {
    for engines in [
        "harper:\n    enabled: false\n  languagetool:\n    enabled: true\n    url: http://127.0.0.1:9",
        "harper:\n    enabled: false\n  languagetool:\n    enabled: false",
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("a real path");
        let db = root.join("index.db");
        let text = "This is an test of the the thing.\n";
        let file = root.join("doc.md");
        std::fs::write(&file, text).unwrap();
        std::fs::write(
            root.join(".languagecheck.yaml"),
            format!("engines:\n  {engines}\n"),
        )
        .unwrap();
        index_workspace(&root, &db);

        let mut child = server();
        initialize(&mut child, &root, &db);
        let answer = check(&mut child, 10, text, None, file.to_str());
        let rules: Vec<_> = answer.diagnostics.iter().map(|d| &d.rule_id).collect();
        assert!(
            !rules.iter().any(|rule| rule.starts_with("harper.")),
            "{engines}: {rules:?}"
        );
        child.kill().ok();
    }
}

#[test]
fn a_stored_result_is_not_served_for_the_file_read_as_another_language() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let file = dir.path().join("a.txt");
    let text = "Some words.\n\n% this is a recieve mistake\n";
    std::fs::write(&file, text).unwrap();
    let mut read_as = |id, language: &str| {
        let request = request::Payload::CheckProse(CheckRequest {
            text: text.into(),
            language_id: language.into(),
            file_path: Some(file.to_string_lossy().into_owned()),
            ..Default::default()
        });
        match ask(&mut child, id, request).payload {
            Some(response::Payload::CheckProse(answer)) => answer,
            other => panic!("{other:?}"),
        }
    };
    assert!(!rules_at(&read_as(10, "markdown"), text, "recieve").is_empty());
    let answer = read_as(11, "latex");
    assert!(!answer.served_from_cache);
    assert_eq!(rules_at(&answer, text, "recieve"), Vec::<String>::new());
    assert!(read_as(12, "latex").served_from_cache);
    child.kill().ok();
}

/// The editor starts the server wherever the editor itself was started, so a
/// relative path to a pack has to mean the workspace's directory and not the
/// server's. Each of the two keys that can name one is tried alone.
#[test]
fn a_relative_path_to_a_pack_is_read_from_the_workspace() {
    for setting in [
        "search_paths: [packs]",
        "dictionary_paths: { de: packs, de-DE: packs }",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            ".languagecheck.yaml",
            &format!(
                "engines:\n  spell_language: de-DE\n  harper: false\n  languagetool: false\n  \
                 hunspell:\n    enabled: true\n    languages: [de]\n    {setting}\n"
            ),
        );
        write("packs/de_DE.aff", "SET UTF-8\n\nSFX S Y 1\nSFX S 0 es .\n");
        write("packs/de_DE.dic", "1\nHaus/S\n");
        write(".languagecheck/dictionary.de.txt", "Zorbhaus/Haus\n");

        let mut child = server();
        initialize(&mut child, dir.path(), &dir.path().join("index.db"));
        let text = "Haus Zorbhaus Zorbhauses Hauss\n";
        let answer = check(&mut child, 2, text, None, None);
        let marked: Vec<&str> = answer
            .diagnostics
            .iter()
            .map(|d| &text[d.start_byte as usize..d.end_byte as usize])
            .collect();
        child.kill().ok();
        child.wait().ok();

        assert_eq!(marked, ["Hauss"], "with {setting}");
    }
}

/// A provider named as in the documentation, with a script of the workspace's as its
/// argument. Editing the script has to show at the next check, in the same server and in
/// one started later on the index the first left.
#[cfg(unix)]
#[test]
fn a_provider_runs_in_the_workspace_and_its_script_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let says = |message: &str| {
        let finding = format!(r#"[{{"start_byte":0,"end_byte":4,"message":"{message}"}}]"#);
        let script = format!("cat > /dev/null\necho '{finding}'\n");
        std::fs::create_dir_all(dir.path().join("tools")).unwrap();
        std::fs::write(dir.path().join("tools/check.sh"), script).unwrap();
    };
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines:\n  harper: false\n  languagetool: false\n  external:\n    \
         - { name: house, command: sh, args: [tools/check.sh] }\n",
    )
    .unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "Some text.\n").unwrap();
    let db = dir.path().join("index.db");
    let checked = |child: &mut Child, id: u64| -> Vec<String> {
        let path = file.to_string_lossy();
        let answer = check(child, id, "Some text.\n", None, Some(&path));
        answer.diagnostics.into_iter().map(|d| d.message).collect()
    };

    says("first");
    let mut child = server();
    initialize(&mut child, dir.path(), &db);
    assert_eq!(checked(&mut child, 2), ["first"]);
    says("second one");
    assert_eq!(checked(&mut child, 3), ["second one"]);
    child.kill().ok();
    child.wait().ok();

    says("the third one");
    let mut child = server();
    initialize(&mut child, dir.path(), &db);
    assert_eq!(checked(&mut child, 2), ["the third one"]);
    child.kill().ok();
    child.wait().ok();
}

/// Someone can ask for one check of what their `exclude` leaves out. That
/// reaches no further: not into `node_modules`, and not past `include`. Where
/// nothing is checked, the answer says which key is why.
#[test]
fn only_the_configs_own_exclude_can_be_set_aside_for_a_check() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join(".languagecheck.yaml"),
        "engines: { harper: true }\ninclude: [docs, node_modules]\nexclude: [docs/drafts, '**/node_modules/**/*.md']\n",
    )
    .unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let text = "They recieve it.\n";
    let mut found = |id, file: &str, set_exclude_aside| {
        let request = request::Payload::CheckProse(CheckRequest {
            text: text.into(),
            language_id: "markdown".into(),
            file_path: Some(dir.path().join(file).to_string_lossy().into_owned()),
            set_exclude_aside,
            ..Default::default()
        });
        match ask(&mut child, id, request).payload {
            Some(response::Payload::CheckProse(answer)) => {
                let any = !rules_at(&answer, text, "recieve").is_empty();
                (any, answer.rejected_by)
            }
            other => panic!("{other:?}"),
        }
    };
    let checked = (true, String::new());
    let turned_away = |by: &str| (false, by.to_string());
    assert_eq!(found(10, "docs/a.md", false), checked);
    assert_eq!(found(11, "docs/drafts/b.md", false), turned_away("exclude"));
    assert_eq!(found(12, "docs/drafts/b.md", true), checked);
    assert_eq!(
        found(13, "node_modules/p/c.md", true),
        turned_away("exclude")
    );
    assert_eq!(found(14, "notes/d.md", true), turned_away("include"));
    // It held for that one check.
    assert_eq!(found(15, "docs/drafts/b.md", false), turned_away("exclude"));
    // No key turns the config away. It is never checked.
    assert_eq!(found(16, ".languagecheck.yaml", false), turned_away(""));
    child.kill().ok();
}

/// Whole and in windows, and again when the engines' answer comes from the index.
#[test]
fn a_directive_that_does_nothing_is_reported_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let path = dir.path().join("a.md");
    let text = "This is fine.\n\n<!-- lang-check-disabled -->\n\nThis is fine too.\n";
    let at = u32::try_from(text.find("lang-check").unwrap()).unwrap();
    let expected = vec![(at, at + 19, "languagecheck.bad-directive".to_string())];

    for id in [2, 3] {
        let whole = check(&mut child, id, text, None, path.to_str());
        assert_eq!(findings(&whole), expected);
    }
    let end = u32::try_from(text.len()).unwrap();
    let mut together = Vec::new();
    for (id, window) in (4..).zip([(0, at), (at, at + 5), (at + 5, end)]) {
        let part = check(&mut child, id, text, Some(window), path.to_str());
        together.extend(findings(&part));
    }
    child.kill().ok();
    assert_eq!(together, expected);
}

/// The words reported in `text`.
fn words_reported(child: &mut Child, id: u64, text: &str, path: &str) -> Vec<String> {
    check(child, id, text, None, Some(path))
        .diagnostics
        .iter()
        .map(|d| text[d.start_byte as usize..d.end_byte as usize].to_string())
        .collect()
}

#[test]
fn an_ignored_finding_stays_ignored_while_the_text_beside_it_changes() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(".languagecheck.yaml"), "").unwrap();
    let path = dir.path().join("a.md");
    let path = path.to_str().unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));

    let text = "We recieve mail and teh parcels.";
    let answer = check(&mut child, 10, text, None, Some(path));
    let first = &answer.diagnostics[0];
    let ignore = request::Payload::Ignore(lang_check::checker::IgnoreRequest {
        message: first.message.clone(),
        text: text.into(),
        start_byte: first.start_byte,
        end_byte: first.end_byte,
        ..Default::default()
    });
    ask(&mut child, 11, ignore);
    assert_eq!(words_reported(&mut child, 12, text, path), ["teh"]);

    // A fix, then words typed by hand; the same slip elsewhere is another finding.
    for (id, text, reported) in [
        (13, "We recieve mail and the parcels.", &[][..]),
        (14, "They recieve big mail and the parcels.", &[]),
        (
            15,
            "They recieve big mail and the parcels they recieve.",
            &["recieve"],
        ),
    ] {
        assert_eq!(words_reported(&mut child, id, text, path), reported);
    }
    child.kill().ok();

    // Kept for the next session, which has not seen any of it happen.
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let text = "They recieve big mail and the parcels.";
    assert_eq!(words_reported(&mut child, 16, text, path), [] as [&str; 0]);
    child.kill().ok();
}

#[test]
fn an_unreadable_list_of_ignored_findings_is_said_and_kept() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(".languagecheck.yaml"), "").unwrap();
    std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
    let list = dir.path().join(".languagecheck/ignores.json");
    std::fs::write(&list, "{").unwrap();
    let mut child = server();
    let answer = initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    child.kill().ok();
    assert!(
        answer
            .warnings
            .iter()
            .any(|w| w.contains("Could not read the ignored findings")),
        "{:?}",
        answer.warnings
    );
    assert_eq!(std::fs::read_to_string(&list).unwrap(), "{");
}

#[test]
fn an_ignore_that_cannot_be_saved_is_said_and_holds_until_the_end() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(".languagecheck.yaml"), "").unwrap();
    let path = dir.path().join("a.md");
    let path = path.to_str().unwrap();
    let mut child = server();
    initialize(&mut child, dir.path(), &dir.path().join("index.db"));
    let text = "We recieve mail.";
    let found = check(&mut child, 10, text, None, Some(path)).diagnostics;
    // A folder stands where the list is written.
    std::fs::create_dir_all(dir.path().join(".languagecheck/ignores.json")).unwrap();
    let ignore = request::Payload::Ignore(lang_check::checker::IgnoreRequest {
        message: found[0].message.clone(),
        text: text.into(),
        start_byte: found[0].start_byte,
        end_byte: found[0].end_byte,
        ..Default::default()
    });
    let answer = ask(&mut child, 11, ignore);
    let said = format!("{answer:?}");
    assert!(said.contains("could not be saved"), "{said}");
    assert_eq!(words_reported(&mut child, 12, text, path), [] as [&str; 0]);
    child.kill().ok();
}
