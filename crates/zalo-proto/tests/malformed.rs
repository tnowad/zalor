//! Malformed input must produce errors, never panics.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use zalo_proto::auth::{ParamCipher, ParamCipherError};
use zalo_proto::session::{ResponseError, SessionKeyError};
use zalo_proto::ws::{self, CipherKey, Encrypt, Frame, Payload, WsError, cmd};
use zalo_proto::{CipherError, SessionCipher};

/// Deterministic pseudo-random bytes (xorshift), so the test needs no RNG crate.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

#[test]
fn param_cipher_inputs() {
    assert_eq!(
        ParamCipher::new(0, "imei", 1, "a").unwrap_err(),
        ParamCipherError::MissingInput
    );
    assert_eq!(
        ParamCipher::new(24, "", 1, "a").unwrap_err(),
        ParamCipherError::MissingInput
    );
    assert_eq!(
        ParamCipher::new(24, "imei", 0, "a").unwrap_err(),
        ParamCipherError::MissingInput
    );
    // Empty zcid_ext is allowed (md5 of "" is still 32 hex chars).
    assert!(ParamCipher::new(24, "imei", 1, "").is_ok());
    for bad in ["", "ABC", &"A".repeat(23), &"é".repeat(40)] {
        assert_eq!(
            ParamCipher::from_parts(bad.to_owned(), "abc".into()).unwrap_err(),
            ParamCipherError::InvalidZcid,
            "{bad}"
        );
    }
}

#[test]
fn cbc_decrypt_garbage() {
    let pc = ParamCipher::new(24, "imei", 1, "abcdef").unwrap();
    let s = SessionCipher::from_key(&[3; 16]).unwrap();
    let good = s.encrypt("hello world");
    let mut inputs: Vec<String> = vec![
        String::new(),
        "%".into(),
        "%G0".into(),
        "%C3".into(),
        "@@@@".into(),
        "AAAA".into(), // 3 bytes, not a block
        B64.encode([0u8; 16]),
        B64.encode([0u8; 17]),
        good[..good.len() - 4].to_owned(),
        " \n".into(),
    ];
    for i in 0..200 {
        inputs.push(B64.encode(noise(i, (i as usize % 5) * 16)));
        inputs.push(String::from_utf8_lossy(&noise(i + 1000, 40)).into_owned());
    }
    for inp in &inputs {
        let _ = pc.decrypt(inp);
        let _ = s.decrypt(inp);
        let _ = s.decrypt_json::<Value>(inp);
    }
    assert!(matches!(
        s.decrypt(&B64.encode([0u8; 16])),
        Err(CipherError::Decrypt | CipherError::Utf8)
    ));
    assert!(matches!(
        s.decrypt("%zz"),
        Err(CipherError::PercentEncoding)
    ));
    assert!(matches!(s.decrypt("@@@@"), Err(CipherError::Base64(_))));
    // Right ciphertext, wrong key.
    let other = SessionCipher::from_key(&[4; 16]).unwrap();
    assert!(other.decrypt(&good).is_err() || other.decrypt(&good).unwrap() != "hello world");
}

#[test]
fn session_keys() {
    assert!(matches!(
        SessionCipher::from_enk("not base64!"),
        Err(SessionKeyError::Base64(_))
    ));
    assert!(matches!(
        SessionCipher::from_enk(""),
        Err(SessionKeyError::Length(0))
    ));
    assert!(matches!(
        SessionCipher::from_enk(&B64.encode([1; 15])),
        Err(SessionKeyError::Length(15))
    ));
    assert!(matches!(
        SessionCipher::from_key(&[1; 33]),
        Err(SessionKeyError::Length(33))
    ));
    // Debug never prints the key.
    let dbg = format!("{:?}", SessionCipher::from_key(&[0xAB; 16]).unwrap());
    assert!(
        !dbg.contains("171") && !dbg.to_lowercase().contains("ab, "),
        "{dbg}"
    );
    // Nor the ParamCipher's zcid / zcid_ext (they derive the request key).
    let pc = ParamCipher::new(25, "imei-x", 1_733_400_000_000, "9a3f1c2b7e").unwrap();
    let dbg = format!("{pc:?}");
    assert!(
        !dbg.contains(pc.zcid()) && !dbg.contains(pc.zcid_ext()) && !dbg.contains(pc.encrypt_key()),
        "{dbg}"
    );
}

#[test]
fn response_bodies() {
    let s = SessionCipher::from_key(&[3; 16]).unwrap();
    let bodies: [&[u8]; 9] = [
        b"",
        b"null",
        b"[]",
        b"{}",
        b"{\"error_code\":\"x\"}",
        b"{\"error_code\":0,\"data\":\"AAAA\"}",
        b"{\"error_code\":0,\"data\":\"%\"}",
        b"\xff\xfe",
        b"{\"error_code\":0,\"data\":",
    ];
    for b in bodies {
        assert!(
            s.decode_response(b).is_err(),
            "{}",
            String::from_utf8_lossy(b)
        );
    }
    // A numeric string code is accepted (the server sends `"19000"` at times).
    assert_eq!(
        s.decode_response(b"{\"error_code\":\"0\"}").unwrap(),
        Value::Null
    );
    // Decrypts fine but is not JSON: returned as a string.
    let body =
        serde_json::to_vec(&json!({"error_code": 0, "data": s.encrypt("not json")})).unwrap();
    assert_eq!(s.decode_response(&body).unwrap(), json!("not json"));
    // Inner envelope with a non-integer error_code.
    let body =
        serde_json::to_vec(&json!({"error_code": 0, "data": s.encrypt("{\"error_code\":\"x\"}")}))
            .unwrap();
    assert!(matches!(
        s.decode_response(&body),
        Err(ResponseError::Envelope(_))
    ));
    for i in 0..300 {
        let _ = s.decode_response(&noise(i, i as usize % 64));
    }
}

#[test]
fn short_and_random_frames() {
    for n in 0..4 {
        assert!(matches!(Frame::decode(&vec![1; n]), Err(WsError::TooShort(m)) if m == n));
    }
    let empty = Frame::decode(&[1, 2, 0, 1]).unwrap();
    assert!(empty.payload.is_empty());
    assert!(matches!(empty.parse_payload(), Err(WsError::Json(_))));
    let key = CipherKey::from_bytes(&[1; 32]).unwrap();
    for i in 0..500 {
        let bytes = noise(i, i as usize % 80);
        if let Ok(f) = Frame::decode(&bytes) {
            if let Ok(p) = f.parse_payload() {
                let _ = p.decode_data(Some(&key));
            }
            let _ = ws::cipher_key_from_auth(&f);
        }
    }
}

fn payload(encrypt: Option<i64>, data: Value) -> Payload {
    Payload {
        encrypt,
        data,
        ..Payload::default()
    }
}

#[test]
fn bad_payloads() {
    let key = CipherKey::from_bytes(&[1; 16]).unwrap();
    let k = Some(&key);
    let s = |x: &str| Value::String(x.into());

    assert!(matches!(
        payload(None, json!({})).decode_data(k),
        Err(WsError::UnsupportedEncrypt(None))
    ));
    assert!(matches!(
        payload(Some(4), s("")).decode_data(k),
        Err(WsError::UnsupportedEncrypt(Some(4)))
    ));
    assert!(matches!(
        payload(Some(-1), s("")).decode_data(k),
        Err(WsError::UnsupportedEncrypt(Some(-1)))
    ));
    for e in 1..=3 {
        assert!(matches!(
            payload(Some(e), json!({})).decode_data(k),
            Err(WsError::DataNotString)
        ));
        assert!(matches!(
            payload(Some(e), Value::Null).decode_data(k),
            Err(WsError::DataNotString)
        ));
    }
    let server = Payload {
        error_code: Some(5),
        error_message: Some("x".into()),
        encrypt: Some(0),
        ..Payload::default()
    };
    assert!(matches!(
        server.decode_data(k),
        Err(WsError::Server { code: 5, .. })
    ));

    // encrypt 1: bad base64, not zlib/gzip, truncated gzip, raw deflate (pako rejects it too).
    assert!(matches!(
        ws::decode_data(Encrypt::Base64Inflate, &s("@@"), k),
        Err(WsError::Base64(_))
    ));
    assert!(matches!(
        ws::decode_data(Encrypt::Base64Inflate, &s("AAAA"), k),
        Err(WsError::Inflate(_))
    ));
    assert!(matches!(
        ws::decode_data(Encrypt::Base64Inflate, &s("H4sIAAAA"), k),
        Err(WsError::Inflate(_))
    ));
    assert!(matches!(
        ws::decode_data(Encrypt::Base64Inflate, &s("q1YqSSzJTAEA"), k),
        Err(WsError::Inflate(_))
    ));

    // encrypt 2/3.
    for e in [Encrypt::AesGcmInflate, Encrypt::AesGcm] {
        let blob47 = B64.encode([0u8; 47]);
        let blob48 = B64.encode([0u8; 48]);
        assert!(matches!(
            ws::decode_data(e, &s(&blob48), None),
            Err(WsError::NoCipherKey)
        ));
        assert!(matches!(
            ws::decode_data(e, &s(&blob47), k),
            Err(WsError::BlobTooShort(47))
        ));
        assert!(matches!(
            ws::decode_data(e, &s(&blob48), k),
            Err(WsError::Decrypt)
        ));
        assert!(matches!(
            ws::decode_data(e, &s("%"), k),
            Err(WsError::PercentEncoding)
        ));
        assert!(matches!(
            ws::decode_data(e, &s("@@"), k),
            Err(WsError::Base64(_))
        ));
    }
    // Authentic ciphertext whose plaintext is not zlib / not JSON.
    let blob = B64.encode(key.encrypt(&[0; 16], &[0; 16], b"not compressed"));
    assert!(matches!(
        ws::decode_data(Encrypt::AesGcmInflate, &s(&blob), k),
        Err(WsError::Inflate(_))
    ));
    assert!(matches!(
        ws::decode_data(Encrypt::AesGcm, &s(&blob), k),
        Err(WsError::Json(_))
    ));
    // Tampered tag / aad / iv.
    let good = key.encrypt(&[0; 16], &[0; 16], b"{}");
    for i in [0, 16, good.len() - 1] {
        let mut t = good.clone();
        t[i] ^= 1;
        assert!(matches!(
            ws::decode_data(Encrypt::AesGcm, &s(&B64.encode(&t)), k),
            Err(WsError::Decrypt)
        ));
    }
    // Wrong key.
    let other = CipherKey::from_bytes(&[2; 16]).unwrap();
    assert!(matches!(
        ws::decode_data(Encrypt::AesGcm, &s(&B64.encode(&good)), Some(&other)),
        Err(WsError::Decrypt)
    ));
}

#[test]
fn cipher_keys_and_handshake() {
    for n in [0usize, 1, 15, 17, 31, 33, 64] {
        assert!(matches!(CipherKey::from_bytes(&vec![0; n]), Err(WsError::KeyLength(m)) if m == n));
    }
    assert!(matches!(
        CipherKey::from_base64("***"),
        Err(WsError::Base64(_))
    ));

    let not_auth = Frame::json(cmd::PING, 1, &json!({"key": B64.encode([0; 16])})).unwrap();
    assert!(matches!(
        ws::cipher_key_from_auth(&not_auth),
        Err(WsError::NotAuthFrame(2))
    ));
    for body in [json!({}), json!({"key": ""}), json!({"key": null})] {
        let f = Frame::json(cmd::AUTHEN, 1, &body).unwrap();
        assert!(
            matches!(ws::cipher_key_from_auth(&f), Err(WsError::MissingKey)),
            "{body}"
        );
    }
    let f = Frame::json(cmd::AUTHEN, 1, &json!({"key": 5})).unwrap();
    assert!(matches!(
        ws::cipher_key_from_auth(&f),
        Err(WsError::Json(_))
    ));
    let f = Frame::json(cmd::AUTHEN, 1, &json!({"key": B64.encode([0; 20])})).unwrap();
    assert!(matches!(
        ws::cipher_key_from_auth(&f),
        Err(WsError::KeyLength(20))
    ));
    let f = Frame::new(cmd::AUTHEN, 1, b"{\"key\":".to_vec());
    assert!(matches!(
        ws::cipher_key_from_auth(&f),
        Err(WsError::Json(_))
    ));
}

#[test]
fn inflate_bomb_is_rejected() {
    use base64::Engine as _;
    use std::io::Write as _;
    // ~33 MiB of zeros compresses to a few KiB.
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let chunk = vec![0u8; 1 << 20];
    for _ in 0..33 {
        enc.write_all(&chunk).unwrap();
    }
    let packed = base64::engine::general_purpose::STANDARD.encode(enc.finish().unwrap());
    let err = zalo_proto::ws::decode_data(
        zalo_proto::ws::Encrypt::Base64Inflate,
        &serde_json::Value::String(packed),
        None,
    )
    .unwrap_err();
    assert!(
        matches!(err, zalo_proto::ws::WsError::InflateTooLarge),
        "{err:?}"
    );
}
