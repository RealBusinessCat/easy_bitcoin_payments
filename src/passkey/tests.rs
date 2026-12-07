use super::*;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

fn rp() -> Rp {
    rp_from_base_url("https://pay.example.com").unwrap()
}

// --- a software passkey that plays the browser's and authenticator's part ---

fn cbor_head(major: u8, n: usize) -> Vec<u8> {
    if n < 24 {
        vec![(major << 5) | (n as u8)]
    } else if n < 256 {
        vec![(major << 5) | 24, n as u8]
    } else {
        vec![(major << 5) | 25, (n >> 8) as u8, n as u8]
    }
}
fn cbor_bytes(b: &[u8]) -> Vec<u8> {
    let mut v = cbor_head(2, b.len());
    v.extend_from_slice(b);
    v
}
fn cbor_text(s: &str) -> Vec<u8> {
    let mut v = cbor_head(3, s.len());
    v.extend_from_slice(s.as_bytes());
    v
}

struct Soft {
    pair: EcdsaKeyPair,
    rng: SystemRandom,
    cred_id: Vec<u8>,
}

impl Soft {
    fn new() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        Soft {
            pair,
            rng,
            cred_id: (1..=32u8).collect(),
        }
    }

    fn point(&self) -> Vec<u8> {
        self.pair.public_key().as_ref().to_vec()
    }

    fn cose(&self) -> Vec<u8> {
        let p = self.point();
        let mut v = vec![0xA5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        v.extend_from_slice(&p[1..33]);
        v.extend_from_slice(&[0x22, 0x58, 0x20]);
        v.extend_from_slice(&p[33..65]);
        v
    }

    fn auth_data(&self, rp_id: &str, flags: u8, count: u32, with_cred: bool) -> Vec<u8> {
        let mut v = digest::digest(&digest::SHA256, rp_id.as_bytes())
            .as_ref()
            .to_vec();
        v.push(flags);
        v.extend_from_slice(&count.to_be_bytes());
        if with_cred {
            v.extend_from_slice(&[0u8; 16]);
            v.extend_from_slice(&(self.cred_id.len() as u16).to_be_bytes());
            v.extend_from_slice(&self.cred_id);
            v.extend_from_slice(&self.cose());
        }
        v
    }

    fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
        format!(
            r#"{{"type":"{kind}","challenge":"{}","origin":"{origin}","crossOrigin":false}}"#,
            b64url_encode(challenge)
        )
        .into_bytes()
    }

    /// (clientDataJSON, attestationObject, credential id), all base64url.
    fn register(
        &self,
        rp_id: &str,
        origin: &str,
        challenge: &[u8],
        flags: u8,
    ) -> (String, String, String) {
        let client = Self::client_data("webauthn.create", challenge, origin);
        let auth = self.auth_data(rp_id, flags, 0, true);
        let mut att = vec![0xA3];
        att.extend(cbor_text("fmt"));
        att.extend(cbor_text("none"));
        att.extend(cbor_text("attStmt"));
        att.push(0xA0);
        att.extend(cbor_text("authData"));
        att.extend(cbor_bytes(&auth));
        (
            b64url_encode(&client),
            b64url_encode(&att),
            b64url_encode(&self.cred_id),
        )
    }

    /// (clientDataJSON, authenticatorData, signature), all base64url.
    fn assert(
        &self,
        rp_id: &str,
        origin: &str,
        challenge: &[u8],
        flags: u8,
        count: u32,
    ) -> (String, String, String) {
        let client = Self::client_data("webauthn.get", challenge, origin);
        let auth = self.auth_data(rp_id, flags, count, false);
        let mut msg = auth.clone();
        msg.extend_from_slice(digest::digest(&digest::SHA256, &client).as_ref());
        let sig = self.pair.sign(&self.rng, &msg).unwrap();
        (
            b64url_encode(&client),
            b64url_encode(&auth),
            b64url_encode(sig.as_ref()),
        )
    }

    fn stored(&self, sign_count: u32) -> StoredPasskey {
        StoredPasskey {
            id: 1,
            credential_id: b64url_encode(&self.cred_id),
            public_key: self.point(),
            sign_count,
            name: "test".into(),
            backup_eligible: true,
            backed_up: true,
            created_at: 0,
            last_used_at: None,
        }
    }
}

const CH: &[u8] = b"0123456789abcdef0123456789abcdef";
const UP_AT: u8 = FLAG_UP | FLAG_AT;

// --- base64url and CBOR ---

#[test]
fn base64url_round_trips_and_matches_known_values() {
    assert_eq!(b64url_encode(b""), "");
    assert_eq!(b64url_encode(b"f"), "Zg");
    assert_eq!(b64url_encode(b"fo"), "Zm8");
    assert_eq!(b64url_encode(b"foo"), "Zm9v");
    assert_eq!(b64url_encode(&[0xfb, 0xff]), "-_8");
    assert_eq!(b64url_decode("Zm9v").unwrap(), b"foo");
    assert_eq!(b64url_decode("-_8").unwrap(), vec![0xfb, 0xff]);
    assert_eq!(b64url_decode("Zg==").unwrap(), b"f");
    for n in 0..70usize {
        let data: Vec<u8> = (0..n).map(|i| (i * 7 + 3) as u8).collect();
        assert_eq!(b64url_decode(&b64url_encode(&data)).unwrap(), data, "{n}");
    }
    assert!(b64url_decode("a").is_none());
    assert!(b64url_decode("ab+/").is_none());
    assert!(b64url_decode("ab cd").is_none());
}

#[test]
fn cbor_reads_the_shapes_webauthn_uses() {
    // {1: 2, -1: h'0102', "k": [true, null, 24]}
    let mut d = vec![0xA3, 0x01, 0x02, 0x20];
    d.extend(cbor_bytes(&[1, 2]));
    d.extend(cbor_text("k"));
    d.extend([0x83, 0xF5, 0xF6, 0x18, 24]);
    let (v, used) = read_item(&d, 0).unwrap();
    assert_eq!(used, d.len());
    let Cbor::Map(m) = v else { panic!("not a map") };
    assert_eq!(map_get(&m, &Cbor::Uint(1)), Some(&Cbor::Uint(2)));
    assert_eq!(map_get(&m, &Cbor::Neg(-1)), Some(&Cbor::Bytes(vec![1, 2])));
    assert_eq!(
        map_get(&m, &Cbor::Text("k".into())),
        Some(&Cbor::Array(vec![
            Cbor::Bool(true),
            Cbor::Null,
            Cbor::Uint(24)
        ]))
    );
}

#[test]
fn cbor_refuses_what_it_does_not_understand() {
    assert!(read_item(&[], 0).is_none());
    assert!(read_item(&[0x5F], 0).is_none(), "indefinite length");
    assert!(read_item(&[0xC1, 0x01], 0).is_none(), "tags");
    assert!(read_item(&[0xF9, 0x00, 0x00], 0).is_none(), "floats");
    assert!(read_item(&[0x42, 0x01], 0).is_none(), "bytes cut short");
    assert!(read_item(&[0x9B, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], 0).is_none());
    assert!(
        read_item(&[0x84, 0x01], 0).is_none(),
        "array count beyond the data"
    );
    // Deeply nested arrays are refused, not followed to the bottom.
    let deep = vec![0x81u8; 50];
    assert!(read_item(&deep, 0).is_none());
    assert!(
        read_item(&[0xA1, 0x01], 0).is_none(),
        "map missing its value"
    );
}

// --- the server's address ---

#[test]
fn the_relying_party_comes_from_the_public_address() {
    let r = rp_from_base_url("https://Pay.Example.com/").unwrap();
    assert_eq!(r.id, "pay.example.com");
    assert_eq!(r.origin, "https://pay.example.com");
    let r = rp_from_base_url("https://pay.example.com:443/shop").unwrap();
    assert_eq!(r.origin, "https://pay.example.com");
    let r = rp_from_base_url("https://pay.example.com:8443").unwrap();
    assert_eq!(r.id, "pay.example.com");
    assert_eq!(r.origin, "https://pay.example.com:8443");
    let r = rp_from_base_url("http://localhost:8080").unwrap();
    assert_eq!(
        (r.id.as_str(), r.origin.as_str()),
        ("localhost", "http://localhost:8080")
    );
}

#[test]
fn addresses_that_cannot_hold_passkeys_are_refused_in_plain_words() {
    for base in [
        "https://203.0.113.9",
        "https://203.0.113.9:8443",
        "https://[2001:db8::1]",
        "http://pay.example.com",
        "http://203.0.113.9:8080",
        "ftp://pay.example.com",
        "pay.example.com",
        "https://",
        "https://user@pay.example.com",
        "https://pay.example.com:abc",
    ] {
        let e = rp_from_base_url(base).unwrap_err().to_string();
        assert!(e.contains("web address"), "{base}: {e}");
    }
}

// --- registration ---

#[test]
fn a_good_registration_is_accepted_and_keeps_the_public_key() {
    let s = Soft::new();
    let r = rp();
    let (cd, att, id) = s.register(&r.id, &r.origin, CH, UP_AT | FLAG_BE | FLAG_BS | FLAG_UV);
    let c = verify_registration(&r, CH, true, &cd, &att, &id).unwrap();
    assert_eq!(c.public_key, s.point());
    assert_eq!(c.public_key.len(), 65);
    assert_eq!(c.credential_id, b64url_encode(&s.cred_id));
    assert!(c.backup_eligible && c.backed_up);
    assert_eq!(c.sign_count, 0);
}

#[test]
fn a_registration_is_refused_when_anything_is_off() {
    let s = Soft::new();
    let r = rp();
    let other = b"ffffffffffffffffffffffffffffffff";
    let reg =
        |rp_id: &str, origin: &str, ch: &[u8], flags: u8| s.register(rp_id, origin, ch, flags);
    let ok = reg(&r.id, &r.origin, CH, UP_AT);
    let check =
        |t: (String, String, String), uv: bool| verify_registration(&r, CH, uv, &t.0, &t.1, &t.2);
    assert!(check(ok.clone(), false).is_ok());
    // user verification required but not done
    assert!(check(ok.clone(), true).is_err());
    // answer for a different challenge
    assert!(check(reg(&r.id, &r.origin, other, UP_AT), false).is_err());
    // wrong origin
    let e = check(reg(&r.id, "https://evil.example.net", CH, UP_AT), false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("different web address"), "{e}");
    // made for another site
    assert!(check(reg("evil.example.net", &r.origin, CH, UP_AT), false).is_err());
    // nobody approved
    assert!(check(reg(&r.id, &r.origin, CH, FLAG_AT), false).is_err());
    // no new passkey in the answer
    assert!(check(reg(&r.id, &r.origin, CH, FLAG_UP), false).is_err());
    // credential id that does not match the one inside
    let (cd, att, _) = ok.clone();
    assert!(verify_registration(&r, CH, false, &cd, &att, &b64url_encode(b"another id")).is_err());
    // garbage
    assert!(verify_registration(&r, CH, false, "!!", &ok.1, &ok.2).is_err());
    assert!(verify_registration(&r, CH, false, &ok.0, "AAAA", &ok.2).is_err());
    // a get answer is not a create answer
    let (cd, ad, _) = s.assert(&r.id, &r.origin, CH, FLAG_UP, 1);
    assert!(verify_registration(&r, CH, false, &cd, &ad, &ok.2).is_err());
}

#[test]
fn a_registration_for_another_kind_of_key_is_refused() {
    let s = Soft::new();
    let r = rp();
    // Same answer, but the key says it is RS256 (alg -257).
    let client = Soft::client_data("webauthn.create", CH, &r.origin);
    let mut auth = s.auth_data(&r.id, UP_AT, 0, true);
    let at = auth.len() - s.cose().len();
    auth[at + 4] = 0x39; // alg: negative, two-byte value
    auth.insert(at + 5, 0x00); // -257 is 0x39 0x01 0x00
    auth.insert(at + 5, 0x01);
    let mut att = vec![0xA3];
    att.extend(cbor_text("fmt"));
    att.extend(cbor_text("none"));
    att.extend(cbor_text("attStmt"));
    att.push(0xA0);
    att.extend(cbor_text("authData"));
    att.extend(cbor_bytes(&auth));
    let e = verify_registration(
        &r,
        CH,
        false,
        &b64url_encode(&client),
        &b64url_encode(&att),
        &b64url_encode(&s.cred_id),
    );
    assert!(e.is_err());
}

// --- sign-in answers ---

#[test]
fn a_good_assertion_is_accepted() {
    let s = Soft::new();
    let r = rp();
    let (cd, ad, sig) = s.assert(&r.id, &r.origin, CH, FLAG_UP | FLAG_UV | FLAG_BS, 0);
    let ok = verify_assertion(&r, CH, true, &s.stored(0), &cd, &ad, &sig).unwrap();
    assert_eq!(
        ok,
        AssertionOk {
            new_sign_count: 0,
            backed_up: true
        }
    );
}

#[test]
fn an_assertion_is_refused_when_anything_is_off() {
    let s = Soft::new();
    let r = rp();
    let other_key = Soft::new();
    let (cd, ad, sig) = s.assert(&r.id, &r.origin, CH, FLAG_UP, 0);
    let stored = s.stored(0);
    let run = |cd: &str, ad: &str, sig: &str, uv: bool| {
        verify_assertion(&r, CH, uv, &stored, cd, ad, sig)
    };
    assert!(run(&cd, &ad, &sig, false).is_ok());
    assert!(
        run(&cd, &ad, &sig, true).is_err(),
        "user verification required"
    );
    // a signature from another key
    let (cd2, ad2, sig2) = other_key.assert(&r.id, &r.origin, CH, FLAG_UP, 0);
    assert!(run(&cd2, &ad2, &sig2, false).is_err());
    // a signature over different data (same key, other counter)
    let (_, ad_other, _) = s.assert(&r.id, &r.origin, CH, FLAG_UP, 9);
    assert!(run(&cd, &ad_other, &sig, false).is_err());
    // a damaged signature
    let mut bad_sig = b64url_decode(&sig).unwrap();
    let last = bad_sig.len() - 1;
    bad_sig[last] ^= 0x01;
    assert!(run(&cd, &ad, &b64url_encode(&bad_sig), false).is_err());
    // wrong challenge, origin, site
    let other = b"ffffffffffffffffffffffffffffffff";
    let (c3, a3, s3) = s.assert(&r.id, &r.origin, other, FLAG_UP, 0);
    assert!(run(&c3, &a3, &s3, false).is_err());
    let (c4, a4, s4) = s.assert(&r.id, "https://evil.example.net", CH, FLAG_UP, 0);
    assert!(run(&c4, &a4, &s4, false).is_err());
    let (c5, a5, s5) = s.assert("evil.example.net", &r.origin, CH, FLAG_UP, 0);
    assert!(run(&c5, &a5, &s5, false).is_err());
    // nobody approved
    let (c6, a6, s6) = s.assert(&r.id, &r.origin, CH, 0, 0);
    assert!(run(&c6, &a6, &s6, false).is_err());
    // garbage
    assert!(run("!!", &ad, &sig, false).is_err());
    assert!(run(&cd, "AA", &sig, false).is_err());
}

#[test]
fn the_use_counter_may_stay_at_zero_but_never_go_back() {
    let s = Soft::new();
    let r = rp();
    let try_count = |stored: u32, new: u32| {
        let (cd, ad, sig) = s.assert(&r.id, &r.origin, CH, FLAG_UP, new);
        verify_assertion(&r, CH, false, &s.stored(stored), &cd, &ad, &sig)
    };
    assert!(try_count(0, 0).is_ok(), "synced passkeys stay at 0");
    assert_eq!(try_count(0, 1).unwrap().new_sign_count, 1);
    assert_eq!(try_count(5, 6).unwrap().new_sign_count, 6);
    assert!(try_count(5, 5).is_err(), "same counter again");
    assert!(try_count(5, 4).is_err(), "counter went back");
    assert!(try_count(5, 0).is_err(), "counter reset to zero");
}

// --- options we send ---

#[test]
fn the_options_ask_for_what_password_managers_give() {
    let r = rp();
    let o = registration_options(&r, CH, "handle", "My Shop", &["abc".into()]);
    assert_eq!(o["rp"]["id"], "pay.example.com");
    assert_eq!(o["attestation"], "none");
    assert_eq!(o["pubKeyCredParams"][0]["alg"], -7);
    assert_eq!(o["authenticatorSelection"]["userVerification"], "preferred");
    assert_eq!(o["excludeCredentials"][0]["id"], "abc");
    assert_eq!(o["challenge"], b64url_encode(CH));
    let a = assertion_options(&r, CH, &["abc".into(), "def".into()]);
    assert_eq!(a["rpId"], "pay.example.com");
    assert_eq!(a["allowCredentials"].as_array().unwrap().len(), 2);
}

// --- challenges ---

#[test]
fn a_challenge_works_once_for_what_it_was_issued_for() {
    let c = Challenges::new();
    let ch = c.issue(Purpose::Register, "sess1", 1000);
    let b64 = b64url_encode(&ch);
    assert!(
        c.take(&b64, Purpose::SignIn, "sess1", 1001).is_none(),
        "wrong purpose"
    );
    assert!(
        c.take(&b64, Purpose::Register, "sess2", 1001).is_none(),
        "wrong owner"
    );
    assert_eq!(c.take(&b64, Purpose::Register, "sess1", 1001), Some(ch));
    assert!(
        c.take(&b64, Purpose::Register, "sess1", 1002).is_none(),
        "single use"
    );
    assert!(c.take("!!", Purpose::Register, "sess1", 1002).is_none());
}

#[test]
fn a_challenge_expires_and_a_flood_is_capped() {
    let c = Challenges::new();
    let ch = c.issue(Purpose::StepUp, "s", 1000);
    assert!(c
        .take(
            &b64url_encode(&ch),
            Purpose::StepUp,
            "s",
            1000 + CHALLENGE_SECS + 1
        )
        .is_none());
    let first = c.issue(Purpose::StepUp, "s", 5000);
    for _ in 0..(MAX_PENDING + 5) {
        c.issue(Purpose::StepUp, "s", 5000);
    }
    assert!(c.pending.lock().unwrap().len() <= MAX_PENDING);
    assert!(
        c.take(&b64url_encode(&first), Purpose::StepUp, "s", 5001)
            .is_none(),
        "the oldest one is dropped first"
    );
}

// --- stored passkeys ---

fn db() -> crate::db::Db {
    crate::db::Db::from_connection(Connection::open_in_memory().unwrap()).unwrap()
}

fn new_cred(n: u8) -> NewCredential {
    NewCredential {
        credential_id: b64url_encode(&[n; 16]),
        public_key: vec![4; 65],
        sign_count: 0,
        backup_eligible: true,
        backed_up: false,
    }
}

#[tokio::test]
async fn passkeys_can_be_added_listed_used_and_removed() {
    let db = db();
    db.call(|c| {
        assert!(!any(c)?);
        let a = add(c, &new_cred(1), "  Bitwarden \n on laptop ", 100)?;
        assert_eq!(a.name, "Bitwarden on laptop");
        add(c, &new_cred(2), "Phone", 101)?;
        assert_eq!(count(c)?, 2);
        assert_eq!(
            list(c)?.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["Bitwarden on laptop", "Phone"]
        );
        // the same passkey twice
        assert!(matches!(
            add(c, &new_cred(1), "again", 102),
            Err(AppError::Conflict(_))
        ));
        record_use(c, a.id, 7, true, 200)?;
        let got = get_by_credential(c, &a.credential_id)?.unwrap();
        assert_eq!(
            (got.sign_count, got.backed_up, got.last_used_at),
            (7, true, Some(200))
        );
        assert!(get_by_credential(c, "nope")?.is_none());
        assert!(remove(c, a.id)?);
        assert!(!remove(c, a.id)?);
        assert_eq!(remove_all(c)?, 1);
        assert!(!any(c)?);
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn there_is_a_limit_on_how_many_passkeys_are_kept() {
    let db = db();
    db.call(|c| {
        for n in 0..MAX_PASSKEYS as u8 {
            add(c, &new_cred(n), "k", 1)?;
        }
        assert!(matches!(
            add(c, &new_cred(200), "one more", 1),
            Err(AppError::Conflict(_))
        ));
        Ok(())
    })
    .await
    .unwrap();
}

#[test]
fn names_are_tidied() {
    assert_eq!(clean_name(""), "Passkey");
    assert_eq!(clean_name("   \t "), "Passkey");
    assert_eq!(clean_name("My\u{0}  phone"), "My phone");
    assert_eq!(clean_name(&"x".repeat(100)).chars().count(), 40);
}

#[tokio::test]
async fn the_user_handle_is_made_once_and_kept() {
    let db = db();
    let (a, b) = db
        .call(|c| Ok((user_handle(c)?, user_handle(c)?)))
        .await
        .unwrap();
    assert_eq!(a, b);
    assert_eq!(b64url_decode(&a).unwrap().len(), 32);
}

#[test]
fn passkeys_work_on_the_main_and_the_backup_address() {
    let main = "https://pay.example.com";
    let aliases = vec![
        "https://203-0-113-7.sslip.io".to_string(),
        "not a url".to_string(),
    ];
    let rps = all_rps(main, &aliases);
    assert_eq!(rps.len(), 2, "the bad alias is left out");
    assert_eq!(rps[0].id, "pay.example.com", "main first");
    assert_eq!(rps[1].id, "203-0-113-7.sslip.io");

    // By the address the request came in on.
    assert_eq!(
        rp_for_host(main, &aliases, Some("203-0-113-7.sslip.io"))
            .unwrap()
            .id,
        "203-0-113-7.sslip.io"
    );
    assert_eq!(
        rp_for_host(main, &aliases, Some("PAY.example.com"))
            .unwrap()
            .id,
        "pay.example.com"
    );
    assert_eq!(
        rp_for_host(main, &aliases, Some("evil.example"))
            .unwrap()
            .id,
        "pay.example.com",
        "a stranger's name gets the main address"
    );
    assert_eq!(
        rp_for_host(main, &aliases, None).unwrap().id,
        "pay.example.com"
    );

    // By the origin the browser wrote into the answer.
    let answer = |origin: &str| {
        b64url_encode(format!(r#"{{"type":"webauthn.get","origin":"{origin}"}}"#).as_bytes())
    };
    assert_eq!(
        rp_for_answer(main, &aliases, &answer("https://203-0-113-7.sslip.io"))
            .unwrap()
            .id,
        "203-0-113-7.sslip.io"
    );
    assert_eq!(
        rp_for_answer(main, &aliases, &answer("https://evil.example"))
            .unwrap()
            .id,
        "pay.example.com"
    );
    assert_eq!(
        rp_for_answer(main, &aliases, "%%%").unwrap().id,
        "pay.example.com"
    );
    // Without backups, nothing changes.
    assert_eq!(
        rp_for_host(main, &[], Some("203-0-113-7.sslip.io"))
            .unwrap()
            .id,
        "pay.example.com"
    );
}

// --- boundaries and branches the mutation run found untested ---

// --- fuzz: broken input never crashes or is read past its end ---

#[test]
fn fuzz_the_cbor_reader_never_panics_and_never_reads_past_the_end() {
    const HEADS: [u8; 14] = [
        0x18, 0x19, 0x1A, 0x1B, 0x3B, 0x5B, 0x7B, 0x9B, 0xBB, 0x81, 0xA1, 0xF4, 0xF6, 0x9F,
    ];
    for case in 0..crate::fuzz::cases(20_000) {
        let mut rng = crate::fuzz::Rng::for_case(0xC0B0, case);
        let mut d = rng.bytes(48);
        if case % 2 == 0 && !d.is_empty() {
            d[0] = HEADS[rng.below(HEADS.len() as u64) as usize];
        }
        if let Some((_, used)) = read_item(&d, 0) {
            assert!(
                used >= 1 && used <= d.len(),
                "case {case}: {d:?} used {used}"
            );
        }
    }
}

#[test]
fn fuzz_a_damaged_passkey_answer_never_crashes_the_checks() {
    let s = Soft::new();
    let r = rp();
    let (cd, att, id) = s.register(&r.id, &r.origin, CH, UP_AT);
    let (acd, aad, asig) = s.assert(&r.id, &r.origin, CH, FLAG_UP, 1);
    let (cd_raw, att_raw) = (b64url_decode(&cd).unwrap(), b64url_decode(&att).unwrap());
    let (aad_raw, asig_raw) = (b64url_decode(&aad).unwrap(), b64url_decode(&asig).unwrap());
    let stored = s.stored(0);
    for case in 0..crate::fuzz::cases(2_000) {
        let mut rng = crate::fuzz::Rng::for_case(0xBA55, case);
        let bad_att = b64url_encode(&rng.mutate(&att_raw));
        let bad_cd = b64url_encode(&rng.mutate(&cd_raw));
        let _ = verify_registration(&r, CH, false, &cd, &bad_att, &id);
        let _ = verify_registration(&r, CH, false, &bad_cd, &att, &id);
        // A sign-in answer with its signed parts changed must never be accepted.
        let bad_ad = b64url_encode(&rng.mutate(&aad_raw));
        let bad_sig = b64url_encode(&rng.mutate(&asig_raw));
        if bad_ad != aad {
            assert!(
                verify_assertion(&r, CH, false, &stored, &acd, &bad_ad, &asig).is_err(),
                "case {case}: changed authenticator data was accepted"
            );
        }
        if bad_sig != asig {
            assert!(
                verify_assertion(&r, CH, false, &stored, &acd, &aad, &bad_sig).is_err(),
                "case {case}: a changed signature was accepted"
            );
        }
        // Random text where base64url is expected.
        let junk = String::from_utf8_lossy(&rng.bytes(40)).to_string();
        let _ = b64url_decode(&junk);
        let _ = verify_registration(&r, CH, false, &junk, &junk, &junk);
    }
}

/// `levels` arrays inside each other, with one number at the bottom.
fn nest(levels: usize) -> Vec<u8> {
    let mut v = vec![0x81u8; levels];
    v.push(0x00);
    v
}

#[test]
fn nesting_is_followed_to_the_set_depth_and_no_further() {
    let max = MAX_CBOR_DEPTH as usize;
    assert!(read_item(&nest(max), 0).is_some());
    assert!(read_item(&nest(max + 1), 0).is_none());
    // Inside a map the value (and the key) sit one level deeper.
    let value = |levels: usize| {
        let mut v = vec![0xA1, 0x00];
        v.extend(nest(levels));
        v
    };
    assert!(read_item(&value(max - 1), 0).is_some());
    assert!(
        read_item(&value(max), 0).is_none(),
        "too deep in a map value"
    );
    let key = |levels: usize| {
        let mut v = vec![0xA1];
        v.extend(nest(levels));
        v.push(0x00);
        v
    };
    assert!(read_item(&key(max - 1), 0).is_some());
    assert!(read_item(&key(max), 0).is_none(), "too deep in a map key");
}

#[test]
fn cbor_numbers_of_every_size_and_their_edges() {
    assert_eq!(
        read_item(&[0x19, 0x01, 0x00], 0),
        Some((Cbor::Uint(256), 3))
    );
    assert_eq!(
        read_item(&[0x1A, 0, 1, 0, 0], 0),
        Some((Cbor::Uint(65_536), 5))
    );
    assert_eq!(
        read_item(&[0x1B, 0, 0, 0, 1, 0, 0, 0, 0], 0),
        Some((Cbor::Uint(1u64 << 32), 9))
    );
    assert!(read_item(&[0x19, 0x01], 0).is_none(), "cut short");
    assert!(read_item(&[0x1A, 0, 1], 0).is_none(), "cut short");
    assert!(read_item(&[0x1B, 0, 0, 0], 0).is_none(), "cut short");
    assert_eq!(read_item(&[0xF4], 0), Some((Cbor::Bool(false), 1)));
    assert_eq!(read_item(&[0xF5], 0), Some((Cbor::Bool(true), 1)));
    let mut largest = vec![0x3B];
    largest.extend((i64::MAX as u64).to_be_bytes());
    assert_eq!(read_item(&largest, 0), Some((Cbor::Neg(i64::MIN), 9)));
    let mut too_far = vec![0x3B];
    too_far.extend((i64::MAX as u64 + 1).to_be_bytes());
    assert!(read_item(&too_far, 0).is_none());
}

#[test]
fn a_count_that_exactly_fits_the_bytes_left_is_fine_one_more_is_not() {
    assert_eq!(
        read_item(&[0x82, 0, 0], 0),
        Some((Cbor::Array(vec![Cbor::Uint(0), Cbor::Uint(0)]), 3))
    );
    assert!(read_item(&[0x83, 0, 0], 0).is_none());
    assert_eq!(
        read_item(&[0xA1, 0, 0], 0),
        Some((Cbor::Map(vec![(Cbor::Uint(0), Cbor::Uint(0))]), 3))
    );
    assert!(
        read_item(&[0xA2, 0, 0, 0], 0).is_none(),
        "two entries need four items"
    );
}

#[test]
fn a_passkey_key_must_be_a_whole_p256_point() {
    let key = |x: &[u8], y: &[u8]| {
        let mut v = vec![0xA5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21];
        v.extend(cbor_bytes(x));
        v.push(0x22);
        v.extend(cbor_bytes(y));
        read_item(&v, 0).unwrap().0
    };
    let point = cose_es256_point(&key(&[1u8; 32], &[2u8; 32])).unwrap();
    assert_eq!(point.len(), 65);
    assert_eq!(point[0], 0x04);
    for (x, y) in [(31, 32), (32, 31), (33, 32), (32, 33), (0, 0), (32, 0)] {
        assert!(
            cose_es256_point(&key(&vec![1u8; x], &vec![2u8; y])).is_err(),
            "x {x} bytes, y {y} bytes"
        );
    }
}

#[test]
fn an_address_with_no_host_cannot_hold_passkeys() {
    assert!(rp_from_base_url("https://:8080").is_err());
    assert!(rp_from_base_url("http://:80").is_err());
}

/// A "none" attestation object around the given authenticator data.
fn attest(auth: &[u8]) -> String {
    let mut att = vec![0xA3];
    att.extend(cbor_text("fmt"));
    att.extend(cbor_text("none"));
    att.extend(cbor_text("attStmt"));
    att.push(0xA0);
    att.extend(cbor_text("authData"));
    att.extend(cbor_bytes(auth));
    b64url_encode(&att)
}

#[test]
fn the_credential_id_may_be_up_to_1023_bytes_and_never_empty() {
    let r = rp();
    let with_id_of = |n: usize| {
        let mut s = Soft::new();
        s.cred_id = vec![9u8; n];
        let (cd, att, id) = s.register(&r.id, &r.origin, CH, UP_AT);
        verify_registration(&r, CH, false, &cd, &att, &id)
    };
    assert!(with_id_of(1).is_ok());
    assert!(with_id_of(1023).is_ok());
    assert!(with_id_of(1024).is_err(), "one byte too long");
    assert!(with_id_of(0).is_err(), "an empty id is no id");
}

#[test]
fn an_answer_that_claims_more_than_it_carries_is_refused() {
    let s = Soft::new();
    let r = rp();
    let client = b64url_encode(&Soft::client_data("webauthn.create", CH, &r.origin));
    let claimed = b64url_encode(&s.cred_id);
    // The id length says 40 bytes but only 5 follow.
    let mut auth = s.auth_data(&r.id, UP_AT, 0, false);
    auth.extend_from_slice(&[0u8; 16]);
    auth.extend_from_slice(&40u16.to_be_bytes());
    auth.extend_from_slice(&[1u8; 5]);
    assert!(verify_registration(&r, CH, false, &client, &attest(&auth), &claimed).is_err());
    // Less than the 18 bytes that must follow the header.
    for extra in [0usize, 10, 17] {
        let mut auth = s.auth_data(&r.id, UP_AT, 0, false);
        auth.extend(vec![0u8; extra]);
        assert!(
            verify_registration(&r, CH, false, &client, &attest(&auth), &claimed).is_err(),
            "{extra} bytes after the header"
        );
    }
}

#[test]
fn the_backup_flags_are_reported_as_they_were_set() {
    let s = Soft::new();
    let r = rp();
    let registered = |flags: u8| {
        let (cd, att, id) = s.register(&r.id, &r.origin, CH, flags);
        verify_registration(&r, CH, false, &cd, &att, &id).unwrap()
    };
    let plain = registered(UP_AT);
    assert!(!plain.backup_eligible && !plain.backed_up);
    let eligible = registered(UP_AT | FLAG_BE);
    assert!(eligible.backup_eligible && !eligible.backed_up);
    let synced = registered(UP_AT | FLAG_BE | FLAG_BS);
    assert!(synced.backup_eligible && synced.backed_up);

    let (cd, ad, sig) = s.assert(&r.id, &r.origin, CH, FLAG_UP, 0);
    let ok = verify_assertion(&r, CH, false, &s.stored(0), &cd, &ad, &sig).unwrap();
    assert!(!ok.backed_up, "a sign-in without the flag is not backed up");
}

#[test]
fn a_challenge_lives_exactly_two_minutes() {
    let ch = Challenges::new();
    ch.issue(Purpose::SignIn, "b", 100);
    ch.issue(Purpose::SignIn, "b", 100 + CHALLENGE_SECS);
    let waiting = |ch: &Challenges| ch.pending.lock().unwrap().len();
    assert_eq!(waiting(&ch), 2, "valid on its very last second");
    ch.issue(Purpose::SignIn, "b", 100 + CHALLENGE_SECS + 1);
    assert_eq!(waiting(&ch), 2, "the first one expired and was dropped");
}

#[tokio::test]
async fn the_backup_flags_come_back_from_the_database_as_stored() {
    let db = db();
    db.call(|c| {
        for (n, eligible, backed_up) in [(1u8, false, false), (2, true, false), (3, false, true)] {
            let mut cred = new_cred(n);
            cred.backup_eligible = eligible;
            cred.backed_up = backed_up;
            add(c, &cred, "key", 1)?;
        }
        let flags: Vec<(bool, bool)> = list(c)?
            .iter()
            .map(|p| (p.backup_eligible, p.backed_up))
            .collect();
        assert_eq!(flags, vec![(false, false), (true, false), (false, true)]);
        Ok(())
    })
    .await
    .unwrap();
}
