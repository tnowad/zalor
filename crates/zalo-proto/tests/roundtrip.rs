//! Round trips through the stage 1 primitives with arbitrary inputs.

use std::io::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use zalo_proto::auth::{ParamCipher, signkey, zcid};
use zalo_proto::session::{ResponseError, decode_envelope};
use zalo_proto::ws::{self, CipherKey, Encrypt, Frame, Payload, cmd, sub_cmd};
use zalo_proto::{SessionCipher, ZpwType};

fn texts() -> Vec<String> {
    let mut v: Vec<String> = ["", "a", "{}", "0123456789abcdef", "Nguyễn Văn A 🎉"]
        .into_iter()
        .map(String::from)
        .collect();
    v.push("x".repeat(15));
    v.push("y".repeat(16));
    v.push("z".repeat(17));
    v.push("{\"k\":\"".to_owned() + &"v".repeat(5000) + "\"}");
    v
}

#[test]
fn param_cipher_roundtrip() {
    for t in [ZpwType::Mac, ZpwType::Windows, ZpwType::Linux] {
        for ext in ["abcdef", "0123456789ab", "9"] {
            let pc = ParamCipher::new(t.code(), "imei-1", 1_700_000_000_123, ext).unwrap();
            assert_eq!(pc.encrypt_key().len(), 32);
            assert!(
                pc.zcid()
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
            );
            for s in texts() {
                assert_eq!(pc.decrypt(&pc.encrypt(&s)).unwrap(), s);
            }
            // from_parts reproduces the same key.
            let again = ParamCipher::from_parts(pc.zcid().into(), ext.into()).unwrap();
            assert_eq!(again.encrypt_key(), pc.encrypt_key());
        }
    }
}

#[test]
fn zcid_changes_with_every_input() {
    let base = zcid(25, "imei", 1);
    assert_ne!(base, zcid(24, "imei", 1));
    assert_ne!(base, zcid(25, "imei2", 1));
    assert_ne!(base, zcid(25, "imei", 2));
}

#[test]
fn request_params_are_signed_without_signkey() {
    let pc = ParamCipher::new(24, "imei", 5, "abcdef").unwrap();
    let p = pc.request_params("reqqr", "{}", 24, 698);
    let (last, signed) = p.split_last().unwrap();
    assert_eq!(last.0, "signkey");
    assert_eq!(
        last.1,
        signkey("reqqr", signed.iter().map(|(k, v)| (*k, v.as_str())))
    );
    assert_ne!(
        last.1,
        signkey("getlogininfo", signed.iter().map(|(k, v)| (*k, v.as_str())))
    );
}

#[test]
fn signkey_sorts_like_js() {
    // Upper case sorts before lower case (code units), "a" before "aa".
    let a = signkey("t", [("b", "2"), ("a", "1"), ("aa", "3"), ("B", "0")]);
    assert_eq!(
        a,
        signkey("t", [("B", "0"), ("a", "1"), ("aa", "3"), ("b", "2")])
    );
    let empty: [(&str, &str); 0] = [];
    // md5("zsecuret")
    assert_eq!(signkey("t", empty).len(), 32);
}

#[test]
fn session_roundtrip_all_key_sizes() {
    for n in [16usize, 24, 32] {
        let key: Vec<u8> = (0..n).map(|i| i as u8).collect();
        let s = SessionCipher::from_enk(&B64.encode(&key)).unwrap();
        assert_eq!(s.key_len(), n);
        for t in texts() {
            let enc = s.encrypt(&t);
            assert_eq!(s.decrypt(&enc).unwrap(), t);
            // URL-encoded form decodes too.
            let urlenc = enc
                .replace('+', "%2B")
                .replace('/', "%2F")
                .replace('=', "%3D");
            assert_eq!(s.decrypt(&urlenc).unwrap(), t);
        }
        let v = json!({"imei": "x", "avatar_size": 160});
        assert_eq!(
            s.decrypt_json::<Value>(&s.encrypt_json(&v).unwrap())
                .unwrap(),
            v
        );
    }
}

#[test]
fn session_response_shapes() {
    let s = SessionCipher::from_key(&[9; 16]).unwrap();
    let wrap = |inner: &Value| {
        serde_json::to_vec(&json!({"error_code": 0, "data": s.encrypt(&inner.to_string())}))
            .unwrap()
    };
    // Inner envelope -> its data.
    let body = wrap(&json!({"error_code": 0, "error_message": "", "data": [1, 2]}));
    assert_eq!(s.decode_response(&body).unwrap(), json!([1, 2]));
    // Inner error.
    let body = wrap(&json!({"error_code": 114, "error_message": "nope"}));
    match s.decode_response(&body) {
        Err(ResponseError::Server { code, message, .. }) => {
            assert_eq!((code, message.as_str()), (114, "nope"));
        }
        other => panic!("{other:?}"),
    }
    // Outer error, data never decrypted.
    let body = br#"{"error_code":-1,"error_message":"bad","data":"!!"}"#;
    assert!(matches!(
        s.decode_response(body),
        Err(ResponseError::Server { code: -1, .. })
    ));
    // Plain JSON data passes through.
    let body = br#"{"error_code":0,"data":{"config_vesion":3}}"#;
    assert_eq!(
        s.decode_response(body).unwrap(),
        json!({"config_vesion": 3})
    );
    // decode_envelope with a custom decryptor is not called for plain data.
    let v = decode_envelope(br#"{"error_code":0}"#, |_| unreachable!()).unwrap();
    assert_eq!(v, Value::Null);
}

#[test]
fn frame_roundtrip() {
    for (c, sc) in [
        (0u16, 0u8),
        (1, 1),
        (501, 0),
        (3000, 0),
        (u16::MAX, u8::MAX),
        (0x0102, 7),
    ] {
        for payload in [vec![], b"{}".to_vec(), vec![0xff; 300]] {
            let f = Frame {
                version: 3,
                cmd: c,
                sub_cmd: sc,
                payload,
            };
            let bytes = f.encode();
            assert_eq!(&bytes[1..3], &c.to_le_bytes());
            assert_eq!(Frame::decode(&bytes).unwrap(), f);
        }
    }
    let f = Frame::json(cmd::PING_ACTIVE, sub_cmd::KEEP_ACTIVE, &json!({"a": 1})).unwrap();
    assert_eq!(f.encode(), b"\x01\x04\x00\x02{\"a\":1}");
    // What actually goes out for cmd 4 (capture web-1): subCmd 1, {at, reqId}.
    assert_eq!(
        Frame::keep_active(3, "ab1").encode(),
        b"\x01\x04\x00\x01{\"at\":3,\"reqId\":\"ab1\"}"
    );
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn urlenc(s: &str) -> String {
    s.replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D")
}

#[test]
fn ws_payload_roundtrip() {
    let ev = json!({"data": {"msgs": [{"msgId": "1", "content": "chào"}]}, "n": [1, 2.5, null]});
    let text = ev.to_string();
    for key_len in [16u8, 24, 32] {
        let raw_key: Vec<u8> = (0..key_len).map(|i| i.wrapping_mul(7)).collect();
        let key = CipherKey::from_base64(&B64.encode(&raw_key)).unwrap();
        let iv = [0x11; 16];
        let aad = [0x22; 16];
        let cases = [
            (Encrypt::Base64Inflate, B64.encode(zlib(text.as_bytes()))),
            (Encrypt::Base64Inflate, B64.encode(gzip(text.as_bytes()))),
            (
                Encrypt::AesGcmInflate,
                urlenc(&B64.encode(key.encrypt(&iv, &aad, &zlib(text.as_bytes())))),
            ),
            (
                Encrypt::AesGcmInflate,
                B64.encode(key.encrypt(&iv, &aad, &gzip(text.as_bytes()))),
            ),
            (
                Encrypt::AesGcm,
                urlenc(&B64.encode(key.encrypt(&iv, &aad, text.as_bytes()))),
            ),
        ];
        for (enc, data) in cases {
            let payload = Payload {
                encrypt: Some(enc as i64),
                data: Value::String(data),
                ..Payload::default()
            };
            let frame = Frame::json(cmd::PUSH_MSG_GROUP, 0, &payload).unwrap();
            let back = Frame::decode(&frame.encode())
                .unwrap()
                .parse_payload()
                .unwrap();
            assert_eq!(
                back.decode_data(Some(&key)).unwrap(),
                ev,
                "{enc:?} {key_len}"
            );
        }
    }
    // encrypt 0 returns data unchanged, string or not.
    for data in [json!({"x": 1}), json!("{\"x\":1}"), Value::Null] {
        let p = Payload {
            encrypt: Some(0),
            data: data.clone(),
            ..Payload::default()
        };
        assert_eq!(p.decode_data(None).unwrap(), data);
    }
}

#[test]
fn auth_frame_roundtrip() {
    let key_b64 = B64.encode([5u8; 32]);
    let f = Frame::json(
        cmd::AUTHEN,
        sub_cmd::KEEP_CONNECTION,
        &json!({"key": key_b64, "encrypt": 0, "data": {}}),
    )
    .unwrap();
    let key = ws::cipher_key_from_auth(&Frame::decode(&f.encode()).unwrap()).unwrap();
    let blob = key.encrypt(&[0; 16], &[0; 16], b"[]");
    assert_eq!(key.decrypt(&blob).unwrap(), b"[]");
}
