#[test]
fn backup_answers_need_three_distinct_correct_positions() {
    let m = "abandon ability able about above absent";
    let a = |p: usize, w: &str| super::BackupAnswer {
        position: p,
        word: w.to_string(),
    };
    assert!(super::answers_match(
        m,
        &[a(1, "abandon"), a(3, " ABLE "), a(6, "absent")]
    ));
    assert!(
        !super::answers_match(m, &[a(1, "abandon"), a(3, "able")]),
        "two is not enough"
    );
    assert!(
        !super::answers_match(m, &[a(1, "abandon"), a(1, "abandon"), a(3, "able")]),
        "duplicates"
    );
    assert!(!super::answers_match(
        m,
        &[a(1, "abandon"), a(3, "wrong"), a(6, "absent")]
    ));
    assert!(!super::answers_match(
        m,
        &[a(0, "x"), a(3, "able"), a(6, "absent")]
    ));
    assert!(!super::answers_match(
        m,
        &[a(1, "abandon"), a(3, "able"), a(9, "absent")]
    ));
}

use std::io::{Read, Write};
use std::net::TcpListener;

use super::*;

/// In-memory DB with the stores table (settings self-heals).
fn memory_db() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "CREATE TABLE stores (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            webhook_url TEXT,
            webhook_secret_hash TEXT,
            webhook_secret TEXT,
            policy_json TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE api_keys (
            id TEXT PRIMARY KEY,
            store_id TEXT NOT NULL,
            key_hash TEXT NOT NULL,
            label TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        )",
    )
    .expect("stores table");
    conn
}

/// Mock barkd: answers exactly one request with a canned status+body.
fn spawn_barkd(status_line: &str, body: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let status_line = status_line.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        let mut buf = [0u8; 4096];
        while !request.contains("\r\n\r\n") {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            request.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let response = format!(
            "HTTP/1.1 {status_line}\r\ncontent-type: application/json\r\ncontent-length: \
             {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    format!("http://127.0.0.1:{port}/api/v1")
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

// -- gate behaviour --------------------------------------------------

#[test]
fn gate_opens_only_after_every_step() {
    let conn = memory_db();
    assert!(!recompute_setup_complete(&conn).unwrap());

    settings::set(&conn, "setup_wallet_created", "true").unwrap();
    assert!(!recompute_setup_complete(&conn).unwrap());

    settings::set(&conn, "setup_token_verified", "true").unwrap();
    assert!(!recompute_setup_complete(&conn).unwrap());

    // The backup checkbox is load-bearing: without it, never complete.
    settings::set(&conn, "setup_backup_confirmed", "true").unwrap();
    assert!(!recompute_setup_complete(&conn).unwrap(), "no store yet");

    insert_first_store(&conn, "Test store")
        .unwrap()
        .expect("first store is created");
    assert!(recompute_setup_complete(&conn).unwrap());
    assert!(settings::get_bool(&conn, "setup_complete").unwrap());
}

#[test]
fn gate_response_is_a_503_setup_incomplete() {
    let response = setup_incomplete_response();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

// -- status flow -----------------------------------------------------

#[test]
fn status_reflects_wizard_progress() {
    let conn = memory_db();
    let snapshot = wizard_snapshot(&conn).unwrap();
    assert!(!snapshot.wallet_created);
    assert!(!snapshot.config_written);
    assert!(!snapshot.backup_confirmed);
    assert!(!snapshot.setup_complete);
    assert_eq!(snapshot.store_count, 0);

    settings::set(&conn, "setup_wallet_created", "true").unwrap();
    settings::set(&conn, "setup_token_verified", "true").unwrap();
    settings::set(&conn, "setup_backup_confirmed", "true").unwrap();
    insert_first_store(&conn, "Test store").unwrap().unwrap();
    recompute_setup_complete(&conn).unwrap();

    let snapshot = wizard_snapshot(&conn).unwrap();
    assert!(snapshot.wallet_created);
    assert!(snapshot.config_written);
    assert!(snapshot.backup_confirmed);
    assert!(snapshot.setup_complete);
    assert_eq!(snapshot.store_count, 1);
}

// -- the store step --------------------------------------------------

#[test]
fn second_store_is_refused_and_secrets_are_prepared_once() {
    let conn = memory_db();
    let first = insert_first_store(&conn, "First")
        .unwrap()
        .expect("created");
    assert!(!first.api_key.is_empty());
    // Delegated to store::create: no webhook URL at wizard time, so no
    // webhook secret yet — and the secret is never stored verbatim.
    assert!(first.webhook_secret.is_empty());
    assert_eq!(crate::auth::hash_secret(&first.api_key).len(), 64);

    let second = insert_first_store(&conn, "Second").unwrap();
    assert!(second.is_none(), "the wizard never creates a second store");
}

// -- the token step --------------------------------------------------

#[test]
fn token_verification_failure_path_is_plain_language() {
    let base_url = spawn_barkd("401 Unauthorized", "{}");
    let err = block_on(verify_barkd_token(&base_url, "wrong-token")).unwrap_err();
    let message = match err {
        AppError::BadRequest(message) => message,
        other => panic!("expected a plain-language rejection, got: {other:?}"),
    };
    assert!(message.contains("rejected"), "message: {message}");
    assert!(
        !message.contains("wrong-token"),
        "the token must never appear in errors"
    );
}

#[test]
fn token_verification_succeeds_against_barkd() {
    let base_url = spawn_barkd("200 OK", r#"{"connected": true}"#);
    let connected = block_on(verify_barkd_token(&base_url, "good-token")).unwrap();
    assert_eq!(connected, Some(true));
}

// -- the wallet step -------------------------------------------------

#[test]
fn wallet_create_captures_the_mnemonic_exactly_once() {
    let base_url = spawn_barkd(
        "200 OK",
        r#"{"mnemonic": "word one two three four five six seven eight nine ten eleven twelve"}"#,
    );
    let outcome = block_on(create_till_wallet(
        &base_url,
        "signet",
        DEFAULT_SIGNET_ASP,
        None,
        None,
        false,
    ))
    .unwrap();
    assert!(outcome.created);
    assert!(!outcome.already_exists);
    assert_eq!(
        outcome.mnemonic.as_deref(),
        Some("word one two three four five six seven eight nine ten eleven twelve")
    );
}

#[test]
fn wallet_create_is_honest_when_barkd_hides_the_mnemonic() {
    let base_url = spawn_barkd("200 OK", r#"{"ok": true}"#);
    let outcome = block_on(create_till_wallet(
        &base_url,
        "signet",
        DEFAULT_SIGNET_ASP,
        None,
        None,
        false,
    ))
    .unwrap();
    assert!(outcome.created);
    assert!(outcome.mnemonic.is_none(), "never guessed, never faked");
}

#[test]
fn wallet_create_reports_already_exists_via_the_probe() {
    // barkd refuses the create (wallet exists) but answers the
    // authenticated balance probe.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for expected in ["POST /api/v1/wallet/create", "GET /api/v1/wallet/balance"] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut buf = [0u8; 4096];
            while !request.contains("\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                request.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            assert!(
                request.starts_with(expected),
                "expected {expected}, got: {request}"
            );
            let (status, body) = if expected.starts_with("POST") {
                ("409 Conflict", "{}")
            } else {
                ("200 OK", r#"{"offchain": 0}"#)
            };
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: \
                 {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    let base_url = format!("http://127.0.0.1:{port}/api/v1");
    let outcome = block_on(create_till_wallet(
        &base_url,
        "signet",
        DEFAULT_SIGNET_ASP,
        None,
        Some("token"),
        false,
    ))
    .unwrap();
    assert!(outcome.already_exists);
    assert!(!outcome.created);
    assert!(outcome.mnemonic.is_none());
}

// -- restoring the wallet from the recovery words ----------------------

const WORDS12: &str =
    "abandon ability able about above absent absorb abstract absurd abuse access accident";

/// A mock barkd that records the whole first request (headers and body)
/// and answers every request with the given status line and body.
fn spawn_recording_barkd(
    status_line: &str,
    body: &str,
) -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    let status_line = status_line.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request).to_string();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len = text[..head_end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if request.len() >= head_end + 4 + len {
                        break;
                    }
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&request).to_string());
            let response = format!(
                "HTTP/1.1 {status_line}\r\ncontent-type: application/json\r\ncontent-length: \
                 {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (format!("http://127.0.0.1:{port}/api/v1"), rx)
}

#[test]
fn recovery_words_are_tidied_and_shape_checked_without_echoing_them() {
    assert_eq!(
        clean_recovery_words("  Abandon   ABILITY able\nabout above absent absorb abstract absurd abuse access accident ")
            .unwrap(),
        WORDS12
    );
    for bad in [
        "",
        "abandon ability able",
        "abandon ability able about above absent absorb abstract absurd abuse access",
        "abandon ability able about above absent absorb abstract absurd abuse access acc1dent",
        "abandon ability able about above absent absorb abstract absurd abuse access accident extra",
    ] {
        let msg = format!("{:?}", clean_recovery_words(bad).unwrap_err());
        assert!(msg.contains("12 words"), "{msg}");
        assert!(!msg.contains("abandon"), "the error must not repeat the words");
    }
}

#[test]
fn the_request_never_shows_the_words_in_debug_output() {
    let req = CreateWalletRequest {
        network: None,
        asp_url: None,
        mnemonic: Some(WORDS12.to_string()),
        paper_copies_exist: true,
        mainnet_understood: false,
    };
    let shown = format!("{req:?}");
    assert!(shown.contains("REDACTED"));
    assert!(!shown.contains("abandon") && !shown.contains("accident"));
}

#[test]
fn restoring_sends_the_words_to_barkd_and_never_force() {
    let (base_url, rx) = spawn_recording_barkd("200 OK", r#"{"fingerprint": "abcd1234"}"#);
    let outcome = block_on(create_till_wallet(
        &base_url,
        "signet",
        DEFAULT_SIGNET_ASP,
        Some(WORDS12),
        Some("tok"),
        false,
    ))
    .unwrap();
    assert!(outcome.created);
    assert!(
        outcome.mnemonic.is_none(),
        "restoring never hands words back"
    );
    let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(request.starts_with("POST /api/v1/wallet/create"));
    let body = request.split("\r\n\r\n").nth(1).unwrap();
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["mnemonic"], WORDS12);
    assert_eq!(json["network"], "signet");
    assert!(json.get("force").is_none(), "force must never be sent");
}

#[test]
fn a_new_wallet_request_carries_no_words() {
    let (base_url, rx) = spawn_recording_barkd("200 OK", r#"{"fingerprint": "abcd1234"}"#);
    block_on(create_till_wallet(
        &base_url,
        "signet",
        DEFAULT_SIGNET_ASP,
        None,
        None,
        false,
    ))
    .unwrap();
    let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let body = request.split("\r\n\r\n").nth(1).unwrap();
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert!(json.get("mnemonic").is_none());
}

#[test]
fn a_refused_restore_is_a_plain_message_that_does_not_repeat_barkd() {
    // barkd refuses and then also refuses the balance probe (no wallet):
    // the words were not accepted.
    let (base_url, _rx) = spawn_recording_barkd(
        "500 Internal Server Error",
        r#"{"message": "invalid mnemonic: abandon ability able"}"#,
    );
    let err = block_on(create_till_wallet(
        &base_url,
        "signet",
        DEFAULT_SIGNET_ASP,
        Some(WORDS12),
        Some("tok"),
        false,
    ))
    .err()
    .expect("must fail");
    let msg = format!("{err:?}");
    assert!(msg.contains("did not accept those words"), "{msg}");
    assert!(
        !msg.contains("invalid mnemonic") && !msg.contains("abandon"),
        "{msg}"
    );
}

#[test]
fn restoring_onto_a_server_that_already_has_a_wallet_is_refused() {
    // create refused (409), but the balance probe answers: a wallet exists.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for expected in ["POST /api/v1/wallet/create", "GET /api/v1/wallet/balance"] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut buf = [0u8; 4096];
            while !request.contains("\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                request.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            assert!(
                request.starts_with(expected),
                "expected {expected}: {request}"
            );
            let (status, body) = if expected.starts_with("POST") {
                ("409 Conflict", "{}")
            } else {
                ("200 OK", r#"{"offchain": 0}"#)
            };
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: \
                 {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    let base_url = format!("http://127.0.0.1:{port}/api/v1");
    let err = block_on(create_till_wallet(
        &base_url,
        "signet",
        DEFAULT_SIGNET_ASP,
        Some(WORDS12),
        Some("tok"),
        false,
    ))
    .err()
    .expect("must fail");
    let msg = format!("{err:?}");
    assert!(msg.contains("already has a wallet"), "{msg}");
}

// -- the runtime token override ----------------------------------------

#[test]
fn signet_is_the_default_and_mainnet_needs_the_tick_box() {
    // Nothing chosen: signet, unless the server was started in live mode.
    let (net, asp, mode) = resolve_wallet_choice("test", None, None, false).unwrap();
    assert_eq!(
        (net.as_str(), asp.as_str(), mode),
        ("signet", DEFAULT_SIGNET_ASP, "test")
    );
    let (net, _, mode) = resolve_wallet_choice("live", None, None, true).unwrap();
    assert_eq!((net.as_str(), mode), ("mainnet", "live"));
    // Choosing mainnet on a server started in test mode works, with the
    // tick-box, and gets Second's mainnet server.
    let err = resolve_wallet_choice("test", Some("mainnet"), Some(""), false).unwrap_err();
    let AppError::BadRequest(msg) = err else {
        panic!("expected a plain refusal")
    };
    assert!(msg.contains("Tick the box"), "{msg}");
    let (net, asp, mode) =
        resolve_wallet_choice("test", Some(" Mainnet "), Some("  "), true).unwrap();
    assert_eq!(
        (net.as_str(), asp.as_str(), mode),
        ("mainnet", DEFAULT_MAINNET_ASP, "live")
    );
    // Choosing signet on a server started in live mode works too.
    let (net, asp, mode) = resolve_wallet_choice("live", Some("signet"), None, false).unwrap();
    assert_eq!(
        (net.as_str(), asp.as_str(), mode),
        ("signet", DEFAULT_SIGNET_ASP, "test")
    );
    let (_, asp, _) = resolve_wallet_choice(
        "test",
        Some("mainnet"),
        Some("https://ark.second.tech/"),
        true,
    )
    .unwrap();
    assert_eq!(asp, "https://ark.second.tech");
}

#[test]
fn only_signet_and_mainnet_are_offered_and_the_server_must_match() {
    for net in ["testnet", "regtest", "bitcoin-ish"] {
        assert!(
            resolve_wallet_choice("test", Some(net), None, true).is_err(),
            "{net}"
        );
    }
    // A signet Ark server with mainnet (or the reverse) is refused.
    assert!(
        resolve_wallet_choice("test", Some("mainnet"), Some(DEFAULT_SIGNET_ASP), true).is_err()
    );
    assert!(
        resolve_wallet_choice("test", Some("signet"), Some(DEFAULT_MAINNET_ASP), false).is_err()
    );
}

#[test]
fn runtime_token_overrides_the_env_token() {
    let config = crate::config::Config {
        barkd_token: Some("env-token".to_string()),
        ..crate::config::Config::default()
    };
    assert_eq!(effective_barkd_token(&config).as_deref(), Some("env-token"));

    set_runtime_barkd_token("wizard-token");
    assert_eq!(
        effective_barkd_token(&config).as_deref(),
        Some("wizard-token")
    );

    clear_runtime_barkd_token();
    assert_eq!(effective_barkd_token(&config).as_deref(), Some("env-token"));
}
