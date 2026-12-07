//! Passkeys (WebAuthn) as a second step, next to the authenticator app.
//!
//! What it does and why: instead of typing a 6-digit code, the owner approves
//! with a passkey kept in a password manager (Bitwarden, for example), on a
//! phone, or on a security key. A passkey only answers for the real web address
//! of this server, so a look-alike page cannot collect it the way it can collect
//! a typed code. This file is the checking part only: it never decides who is
//! signed in. The routes that use it come later and always sit behind the
//! password brake.
//!
//! How (background detail): the standard WebAuthn "none attestation" flow with
//! ES256 (ECDSA P-256 with SHA-256), checked with `ring`. A registration is
//! accepted only if it was made for this server's address and the challenge we
//! issued; an assertion only if its signature verifies against a stored public key
//! and its use counter has not gone backwards (synced passkeys keep the counter
//! at 0, which is allowed). We do not ask for or trust attestation (that would
//! rule out password managers) and we do not require hardware-bound keys. Only
//! public values are stored, so a stolen database cannot sign in.

use std::net::IpAddr;
use std::sync::Mutex;

use rand::RngCore;
use ring::digest;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::auth::ct_eq;
use crate::error::AppError;

/// Most passkeys one server keeps.
pub const MAX_PASSKEYS: i64 = 10;
/// How long a challenge we issued stays valid.
const CHALLENGE_SECS: i64 = 120;
/// Most challenges waiting at once (a flood cannot grow memory).
const MAX_PENDING: usize = 32;
const USER_HANDLE_KEY: &str = "passkey_user_handle";
const MAX_CBOR_DEPTH: u32 = 8;

const FLAG_UP: u8 = 0x01;
const FLAG_UV: u8 = 0x04;
const FLAG_BE: u8 = 0x08;
const FLAG_BS: u8 = 0x10;
const FLAG_AT: u8 = 0x40;

const MALFORMED: &str =
    "Your browser's passkey answer was not in the expected form. Nothing was changed.";
const NEEDS_DOMAIN: &str = "Passkeys need this server to have a web address with a name (like pay.example.com) on https://, not a bare IP address.";

fn bad(msg: &str) -> AppError {
    AppError::BadRequest(msg.to_string())
}

// ---------------------------------------------------------------------------
// base64url (what browsers and WebAuthn use), no padding
// ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64[(n & 63) as usize] as char);
        }
    }
    out
}

/// Decode base64url (trailing `=` tolerated). `None` for anything else.
pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = (match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        }) as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            out.push(((buf >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// A small CBOR reader (only what WebAuthn answers use)
// ---------------------------------------------------------------------------

/// One decoded CBOR value. Definite lengths only; no floats, no tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cbor {
    Uint(u64),
    Neg(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Cbor>),
    Map(Vec<(Cbor, Cbor)>),
    Bool(bool),
    Null,
}

/// Decode one item from the start of `d`; returns it and how many bytes it used.
fn read_item(d: &[u8], depth: u32) -> Option<(Cbor, usize)> {
    if depth > MAX_CBOR_DEPTH {
        return None;
    }
    let first = *d.first()?;
    let major = first >> 5;
    let ai = first & 0x1f;
    let (arg, mut pos): (u64, usize) = match ai {
        0..=23 => (ai as u64, 1),
        24 => (*d.get(1)? as u64, 2),
        25 => (u16::from_be_bytes(d.get(1..3)?.try_into().ok()?) as u64, 3),
        26 => (u32::from_be_bytes(d.get(1..5)?.try_into().ok()?) as u64, 5),
        27 => (u64::from_be_bytes(d.get(1..9)?.try_into().ok()?), 9),
        _ => return None,
    };
    match major {
        0 => Some((Cbor::Uint(arg), pos)),
        1 => {
            if arg > i64::MAX as u64 {
                return None;
            }
            Some((Cbor::Neg(-1 - (arg as i64)), pos))
        }
        2 | 3 => {
            let len = usize::try_from(arg).ok()?;
            let end = pos.checked_add(len)?;
            let bytes = d.get(pos..end)?;
            if major == 2 {
                Some((Cbor::Bytes(bytes.to_vec()), end))
            } else {
                Some((Cbor::Text(String::from_utf8(bytes.to_vec()).ok()?), end))
            }
        }
        4 => {
            let n = usize::try_from(arg).ok()?;
            // Every item takes at least one byte, so a count beyond what is left is a lie.
            if n > d.len() - pos {
                return None;
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                let (item, used) = read_item(&d[pos..], depth + 1)?;
                pos += used;
                items.push(item);
            }
            Some((Cbor::Array(items), pos))
        }
        5 => {
            let n = usize::try_from(arg).ok()?;
            if n.checked_mul(2)? > d.len() - pos {
                return None;
            }
            let mut entries = Vec::with_capacity(n);
            for _ in 0..n {
                let (k, used) = read_item(&d[pos..], depth + 1)?;
                pos += used;
                let (v, used) = read_item(&d[pos..], depth + 1)?;
                pos += used;
                entries.push((k, v));
            }
            Some((Cbor::Map(entries), pos))
        }
        7 => match arg {
            20 => Some((Cbor::Bool(false), pos)),
            21 => Some((Cbor::Bool(true), pos)),
            22 => Some((Cbor::Null, pos)),
            _ => None,
        },
        _ => None,
    }
}

fn map_get<'a>(entries: &'a [(Cbor, Cbor)], key: &Cbor) -> Option<&'a Cbor> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

// ---------------------------------------------------------------------------
// This server's address as WebAuthn sees it
// ---------------------------------------------------------------------------

/// The "relying party": the web address passkeys are made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rp {
    /// The host name (for example `pay.example.com`).
    pub id: String,
    /// The exact origin a browser reports (`https://pay.example.com`).
    pub origin: String,
}

/// Work out the relying party from the server's public web address.
/// A bare IP address cannot hold passkeys, and a plain `http://` address only
/// works on `localhost`.
pub fn rp_from_base_url(base: &str) -> Result<Rp, AppError> {
    let lower = base.trim().to_ascii_lowercase();
    let (scheme, rest) = if let Some(r) = lower.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = lower.strip_prefix("http://") {
        ("http", r)
    } else {
        return Err(bad(NEEDS_DOMAIN));
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') || authority.starts_with('[') {
        return Err(bad(NEEDS_DOMAIN));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(p) = port {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return Err(bad(NEEDS_DOMAIN));
        }
    }
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
    if !host_ok || host.parse::<IpAddr>().is_ok() {
        return Err(bad(NEEDS_DOMAIN));
    }
    if scheme == "http" && host != "localhost" && !host.ends_with(".localhost") {
        return Err(bad(NEEDS_DOMAIN));
    }
    let port = match (scheme, port) {
        ("https", Some("443")) | ("http", Some("80")) => None,
        (_, p) => p,
    };
    let origin = match port {
        Some(p) => format!("{scheme}://{host}:{p}"),
        None => format!("{scheme}://{host}"),
    };
    Ok(Rp {
        id: host.to_string(),
        origin,
    })
}

// ---------------------------------------------------------------------------
// What we send the browser
// ---------------------------------------------------------------------------

fn credential_list(ids: &[String]) -> Vec<Value> {
    ids.iter()
        .map(|id| json!({ "type": "public-key", "id": id }))
        .collect()
}

/// Options for `navigator.credentials.create` (binary values as base64url text;
/// the page turns them back into bytes). `existing_ids` stops adding the same
/// Every address passkeys may be used on: the main address first, then any
/// backup address the server also answers on (while moving to your own domain).
/// Addresses that cannot carry passkeys are left out.
pub fn all_rps(main: &str, aliases: &[String]) -> Vec<Rp> {
    let mut out: Vec<Rp> = Vec::new();
    for base in std::iter::once(main).chain(aliases.iter().map(String::as_str)) {
        if let Ok(rp) = rp_from_base_url(base) {
            if !out.iter().any(|r| r.origin == rp.origin) {
                out.push(rp);
            }
        }
    }
    out
}

/// The address a request arrived on (its `Host`), when it is one of the
/// server's own; otherwise the main address. A passkey belongs to the address
/// it was made on, so the backup address keeps working for passkeys made there.
pub fn rp_for_host(main: &str, aliases: &[String], host: Option<&str>) -> Result<Rp, AppError> {
    if let Some(h) = host.map(|h| h.trim().to_ascii_lowercase()) {
        if let Some(rp) = all_rps(main, aliases)
            .into_iter()
            .find(|rp| rp.origin.split_once("://").map(|(_, a)| a) == Some(h.as_str()))
        {
            return Ok(rp);
        }
    }
    rp_from_base_url(main)
}

/// The address a passkey answer says it came from (the origin the browser put
/// in it), when it is one of the server's own; otherwise the main address, so
/// the check then fails with its usual explanation. Safe: the browser writes
/// that origin, and the signature covers it.
pub fn rp_for_answer(
    main: &str,
    aliases: &[String],
    client_data_b64: &str,
) -> Result<Rp, AppError> {
    let origin = b64url_decode(client_data_b64)
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|v| v.get("origin").and_then(Value::as_str).map(str::to_string));
    if let Some(o) = origin {
        if let Some(rp) = all_rps(main, aliases).into_iter().find(|rp| rp.origin == o) {
            return Ok(rp);
        }
    }
    rp_from_base_url(main)
}

/// passkey twice.
pub fn registration_options(
    rp: &Rp,
    challenge: &[u8],
    user_handle_b64: &str,
    account_name: &str,
    existing_ids: &[String],
) -> Value {
    json!({
        "challenge": b64url_encode(challenge),
        "rp": { "id": rp.id, "name": "Easy Bitcoin Payments" },
        "user": { "id": user_handle_b64, "name": account_name, "displayName": account_name },
        "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }],
        "timeout": 120_000,
        "attestation": "none",
        "authenticatorSelection": { "residentKey": "preferred", "userVerification": "preferred" },
        "excludeCredentials": credential_list(existing_ids),
    })
}

/// Options for `navigator.credentials.get`.
pub fn assertion_options(rp: &Rp, challenge: &[u8], allow_ids: &[String]) -> Value {
    json!({
        "challenge": b64url_encode(challenge),
        "rpId": rp.id,
        "timeout": 120_000,
        "userVerification": "preferred",
        "allowCredentials": credential_list(allow_ids),
    })
}

// ---------------------------------------------------------------------------
// Checking what the browser sends back
// ---------------------------------------------------------------------------

struct AuthData<'a> {
    rp_id_hash: &'a [u8],
    flags: u8,
    sign_count: u32,
    rest: &'a [u8],
}

fn parse_auth_data(d: &[u8]) -> Option<AuthData<'_>> {
    if d.len() < 37 {
        return None;
    }
    Some(AuthData {
        rp_id_hash: &d[0..32],
        flags: d[32],
        sign_count: u32::from_be_bytes(d[33..37].try_into().ok()?),
        rest: &d[37..],
    })
}

fn check_auth_flags(ad: &AuthData<'_>, rp: &Rp, require_uv: bool) -> Result<(), AppError> {
    let want = digest::digest(&digest::SHA256, rp.id.as_bytes());
    let want: &[u8] = want.as_ref();
    if ad.rp_id_hash != want {
        return Err(bad(
            "That passkey was made for a different web address than this server's.",
        ));
    }
    if ad.flags & FLAG_UP == 0 {
        return Err(bad("The passkey was not approved by a person."));
    }
    if require_uv && ad.flags & FLAG_UV == 0 {
        return Err(bad(
            "The passkey did not check who you are (fingerprint, face or PIN).",
        ));
    }
    Ok(())
}

fn check_client_data(
    rp: &Rp,
    expect_type: &str,
    challenge: &[u8],
    raw: &[u8],
) -> Result<(), AppError> {
    let v: Value = serde_json::from_slice(raw).map_err(|_| bad(MALFORMED))?;
    if v.get("type").and_then(Value::as_str) != Some(expect_type) {
        return Err(bad(MALFORMED));
    }
    let got = v.get("challenge").and_then(Value::as_str).unwrap_or("");
    if !ct_eq(got, &b64url_encode(challenge)) {
        return Err(bad(
            "That passkey answer was for a different request. Try again.",
        ));
    }
    if v.get("origin").and_then(Value::as_str) != Some(rp.origin.as_str()) {
        return Err(bad(&format!(
            "That passkey answer came from a different web address than {}. Open this page at {} and try again.",
            rp.origin, rp.origin
        )));
    }
    if v.get("crossOrigin").and_then(Value::as_bool) == Some(true) {
        return Err(bad("That passkey answer came from inside another page."));
    }
    Ok(())
}

/// A passkey accepted at registration, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCredential {
    /// base64url of the credential id.
    pub credential_id: String,
    /// 65-byte uncompressed P-256 point.
    pub public_key: Vec<u8>,
    pub sign_count: u32,
    pub backup_eligible: bool,
    pub backed_up: bool,
}

/// The public key as an uncompressed point, from a COSE key (ES256 only).
fn cose_es256_point(key: &Cbor) -> Result<Vec<u8>, AppError> {
    let Cbor::Map(m) = key else {
        return Err(bad(MALFORMED));
    };
    let kty = map_get(m, &Cbor::Uint(1));
    let alg = map_get(m, &Cbor::Uint(3));
    let crv = map_get(m, &Cbor::Neg(-1));
    let x = map_get(m, &Cbor::Neg(-2));
    let y = map_get(m, &Cbor::Neg(-3));
    match (kty, alg, crv, x, y) {
        (
            Some(Cbor::Uint(2)),
            Some(Cbor::Neg(-7)),
            Some(Cbor::Uint(1)),
            Some(Cbor::Bytes(x)),
            Some(Cbor::Bytes(y)),
        ) if x.len() == 32 && y.len() == 32 => {
            let mut point = Vec::with_capacity(65);
            point.push(0x04);
            point.extend_from_slice(x);
            point.extend_from_slice(y);
            Ok(point)
        }
        _ => Err(bad(
            "That passkey uses a kind of key this server does not support yet (it needs ES256).",
        )),
    }
}

/// Check a new passkey. `challenge` is the one we issued for this registration
/// (the caller has already taken it from [`Challenges`]); the three strings are
/// the browser's base64url values.
pub fn verify_registration(
    rp: &Rp,
    challenge: &[u8],
    require_uv: bool,
    client_data_b64: &str,
    attestation_b64: &str,
    credential_id_b64: &str,
) -> Result<NewCredential, AppError> {
    let client_data = b64url_decode(client_data_b64).ok_or_else(|| bad(MALFORMED))?;
    check_client_data(rp, "webauthn.create", challenge, &client_data)?;

    let att = b64url_decode(attestation_b64).ok_or_else(|| bad(MALFORMED))?;
    let (obj, used) = read_item(&att, 0).ok_or_else(|| bad(MALFORMED))?;
    if used != att.len() {
        return Err(bad(MALFORMED));
    }
    let Cbor::Map(entries) = obj else {
        return Err(bad(MALFORMED));
    };
    let Some(Cbor::Bytes(auth_data)) = map_get(&entries, &Cbor::Text("authData".into())) else {
        return Err(bad(MALFORMED));
    };
    let ad = parse_auth_data(auth_data).ok_or_else(|| bad(MALFORMED))?;
    check_auth_flags(&ad, rp, require_uv)?;
    if ad.flags & FLAG_AT == 0 {
        return Err(bad("The answer did not contain a new passkey."));
    }
    // aaguid (16) | credential id length (2) | credential id | COSE public key
    let rest = ad.rest;
    if rest.len() < 18 {
        return Err(bad(MALFORMED));
    }
    let id_len = u16::from_be_bytes([rest[16], rest[17]]) as usize;
    let id_end = 18 + id_len;
    if id_len == 0 || id_len > 1023 || rest.len() < id_end {
        return Err(bad(MALFORMED));
    }
    let cred_id = &rest[18..id_end];
    let (cose, _) = read_item(&rest[id_end..], 0).ok_or_else(|| bad(MALFORMED))?;
    let public_key = cose_es256_point(&cose)?;

    let claimed = b64url_decode(credential_id_b64).ok_or_else(|| bad(MALFORMED))?;
    if claimed != cred_id {
        return Err(bad(MALFORMED));
    }
    Ok(NewCredential {
        credential_id: b64url_encode(cred_id),
        public_key,
        sign_count: ad.sign_count,
        backup_eligible: ad.flags & FLAG_BE != 0,
        backed_up: ad.flags & FLAG_BS != 0,
    })
}

/// A stored passkey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPasskey {
    pub id: i64,
    pub credential_id: String,
    pub public_key: Vec<u8>,
    pub sign_count: u32,
    pub name: String,
    pub backup_eligible: bool,
    pub backed_up: bool,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

/// What a good assertion tells us to remember.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssertionOk {
    pub new_sign_count: u32,
    pub backed_up: bool,
}

/// Check a passkey answer against a stored passkey. `challenge` is the one we
/// issued (already taken from [`Challenges`]).
pub fn verify_assertion(
    rp: &Rp,
    challenge: &[u8],
    require_uv: bool,
    stored: &StoredPasskey,
    client_data_b64: &str,
    authenticator_data_b64: &str,
    signature_b64: &str,
) -> Result<AssertionOk, AppError> {
    let client_data = b64url_decode(client_data_b64).ok_or_else(|| bad(MALFORMED))?;
    check_client_data(rp, "webauthn.get", challenge, &client_data)?;
    let auth_data = b64url_decode(authenticator_data_b64).ok_or_else(|| bad(MALFORMED))?;
    let signature = b64url_decode(signature_b64).ok_or_else(|| bad(MALFORMED))?;
    let ad = parse_auth_data(&auth_data).ok_or_else(|| bad(MALFORMED))?;
    check_auth_flags(&ad, rp, require_uv)?;

    // The signature covers the authenticator data and a hash of the client data.
    let mut signed = auth_data.clone();
    signed.extend_from_slice(digest::digest(&digest::SHA256, &client_data).as_ref());
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, &stored.public_key)
        .verify(&signed, &signature)
        .map_err(|_| bad("That passkey's signature did not check out."))?;

    // A counter that does not go up means a copied passkey. Synced passkeys keep it at 0.
    let new_count = ad.sign_count;
    if (new_count != 0 || stored.sign_count != 0) && new_count <= stored.sign_count {
        return Err(bad(
            "That passkey looks like a copy (its use counter went backwards), so it was refused.",
        ));
    }
    Ok(AssertionOk {
        new_sign_count: new_count,
        backed_up: ad.flags & FLAG_BS != 0,
    })
}

// ---------------------------------------------------------------------------
// Challenges we have issued (in memory, single use)
// ---------------------------------------------------------------------------

/// What a challenge was issued for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Adding a passkey in Settings.
    Register,
    /// Signing in after the password was right.
    SignIn,
    /// Approving a protected action.
    StepUp,
}

struct Pending {
    challenge: Vec<u8>,
    purpose: Purpose,
    binding: String,
    made_at: i64,
}

/// Challenges waiting for an answer. Each is single use, expires after two
/// minutes, and is tied to what it was issued for (`binding` is the session or
/// the half-finished sign-in it belongs to).
#[derive(Default)]
pub struct Challenges {
    pending: Mutex<Vec<Pending>>,
}

impl Challenges {
    pub fn new() -> Self {
        Self::default()
    }

    /// A fresh 32-byte random challenge.
    pub fn issue(&self, purpose: Purpose, binding: &str, now: i64) -> Vec<u8> {
        let mut challenge = vec![0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut challenge);
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        p.retain(|x| now - x.made_at <= CHALLENGE_SECS);
        if p.len() >= MAX_PENDING {
            p.remove(0);
        }
        p.push(Pending {
            challenge: challenge.clone(),
            purpose,
            binding: binding.to_string(),
            made_at: now,
        });
        challenge
    }

    /// Use up a challenge (given back by the page as base64url). `None` when it
    /// is unknown, expired, already used, or issued for something else.
    pub fn take(
        &self,
        challenge_b64: &str,
        purpose: Purpose,
        binding: &str,
        now: i64,
    ) -> Option<Vec<u8>> {
        let want = b64url_decode(challenge_b64)?;
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        p.retain(|x| now - x.made_at <= CHALLENGE_SECS);
        let pos = p
            .iter()
            .position(|x| x.challenge == want && x.purpose == purpose && x.binding == binding)?;
        Some(p.remove(pos).challenge)
    }
}

/// The one challenge store for this server (they only live two minutes, in memory).
pub fn challenges() -> &'static Challenges {
    static STORE: std::sync::OnceLock<Challenges> = std::sync::OnceLock::new();
    STORE.get_or_init(Challenges::new)
}

// ---------------------------------------------------------------------------
// Stored passkeys
// ---------------------------------------------------------------------------

fn row_to_passkey(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredPasskey> {
    Ok(StoredPasskey {
        id: r.get(0)?,
        credential_id: r.get(1)?,
        public_key: r.get(2)?,
        sign_count: r.get::<_, i64>(3)? as u32,
        name: r.get(4)?,
        backup_eligible: r.get::<_, i64>(5)? != 0,
        backed_up: r.get::<_, i64>(6)? != 0,
        created_at: r.get(7)?,
        last_used_at: r.get(8)?,
    })
}

/// All passkeys, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<StoredPasskey>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, credential_id, public_key, sign_count, name, backup_eligible, backed_up, created_at, last_used_at
         FROM admin_passkeys ORDER BY id",
    )?;
    let rows = stmt.query_map([], row_to_passkey)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn count(conn: &Connection) -> Result<i64, AppError> {
    Ok(conn.query_row("SELECT COUNT(*) FROM admin_passkeys", [], |r| r.get(0))?)
}

/// Is at least one passkey set up?
pub fn any(conn: &Connection) -> Result<bool, AppError> {
    Ok(count(conn)? > 0)
}

pub fn get_by_credential(
    conn: &Connection,
    credential_id: &str,
) -> Result<Option<StoredPasskey>, AppError> {
    Ok(conn
        .query_row(
            "SELECT id, credential_id, public_key, sign_count, name, backup_eligible, backed_up, created_at, last_used_at
             FROM admin_passkeys WHERE credential_id = ?1",
            params![credential_id],
            row_to_passkey,
        )
        .optional()?)
}

/// A short plain name for a passkey (control characters dropped, 40 characters).
pub fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let short: String = cleaned.chars().take(40).collect();
    if short.is_empty() {
        "Passkey".to_string()
    } else {
        short
    }
}

/// Store a new passkey.
pub fn add(
    conn: &Connection,
    cred: &NewCredential,
    name: &str,
    now: i64,
) -> Result<StoredPasskey, AppError> {
    if count(conn)? >= MAX_PASSKEYS {
        return Err(AppError::Conflict(format!(
            "You already have {MAX_PASSKEYS} passkeys. Remove one before adding another."
        )));
    }
    if get_by_credential(conn, &cred.credential_id)?.is_some() {
        return Err(AppError::Conflict("That passkey is already added.".into()));
    }
    conn.execute(
        "INSERT INTO admin_passkeys
            (credential_id, public_key, sign_count, name, backup_eligible, backed_up, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            cred.credential_id,
            cred.public_key,
            cred.sign_count as i64,
            clean_name(name),
            cred.backup_eligible as i64,
            cred.backed_up as i64,
            now
        ],
    )?;
    get_by_credential(conn, &cred.credential_id)?
        .ok_or_else(|| AppError::Internal("passkey was not saved".into()))
}

/// Remember a good use of a passkey.
pub fn record_use(
    conn: &Connection,
    id: i64,
    new_sign_count: u32,
    backed_up: bool,
    now: i64,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE admin_passkeys SET sign_count = ?1, backed_up = ?2, last_used_at = ?3 WHERE id = ?4",
        params![new_sign_count as i64, backed_up as i64, now, id],
    )?;
    Ok(())
}

/// Remove one passkey. `true` if there was one.
pub fn remove(conn: &Connection, id: i64) -> Result<bool, AppError> {
    Ok(conn.execute("DELETE FROM admin_passkeys WHERE id = ?1", params![id])? > 0)
}

/// Remove every passkey (turning two-step sign-in off from the console, or a restore).
pub fn remove_all(conn: &Connection) -> Result<usize, AppError> {
    Ok(conn.execute("DELETE FROM admin_passkeys", [])?)
}

/// The stable opaque id WebAuthn wants for the one admin account (made once).
pub fn user_handle(conn: &Connection) -> Result<String, AppError> {
    if let Some(v) = crate::settings::get(conn, USER_HANDLE_KEY)? {
        if !v.is_empty() {
            return Ok(v);
        }
    }
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let handle = b64url_encode(&raw);
    crate::settings::set(conn, USER_HANDLE_KEY, &handle)?;
    Ok(handle)
}

#[cfg(test)]
mod tests;
