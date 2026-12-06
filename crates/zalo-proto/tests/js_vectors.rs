//! Known-answer vectors.
//!
//! None of zca-js, rs-ctdozlite or zcago ship test vectors for these recipes, so
//! every vector below was produced by `tests/gen_vectors.js`: a plain Node
//! (`node:crypto`, `node:zlib`) re-implementation of the zca-js@7d514b9c
//! functions named on each test, run with Node v24. The inputs are fixed values
//! chosen for the tests, not captured traffic.

use serde_json::{Value, json};
use zalo_proto::auth::{ParamCipher, derive_encrypt_key, signkey, zcid};
use zalo_proto::ws::{self, CipherKey, Encrypt, Frame, cmd};
use zalo_proto::{SessionCipher, ZPW_VER, ZpwType};

const IMEI: &str = "6c1f0b4e-3b1a-4d2e-9f00-1234567890ab-e46d793d3452b8cf74f4f732629a5f61";
const TS: u64 = 1_733_400_000_000;
const ZCID_EXT: &str = "9a3f1c2b7e";

const ZCID_23: &str = "F526B6D76E6E6636963CD9AFEEF789F77B596B2EDFDC965F8AEAEFD2432C834D08CE8D0C4B9DD7154DF31F1A74D298488D07B650E99E805F6378C4E34D0F813BCA8766DE4FE5AB0F29B4DF74C2C5BB6B4F015FC1464C19FCC2176D2AE21F9CB0";
const ZCID_24: &str = "71274C08A360DE3998D18F12FAB420F9B5EF9A7438A1467DF9B94821F74CEF865ADC3D201AE3AE036D5405D1608BD2862057A8BDEF7D4C9262B9D2BF7FE10CBDD1EF4AF0814D3C3D5EB243043A72A6C4C40978323678F400DF8DF13766B90A48";
const ZCID_25: &str = "83D55C707C90CF7B4C6A53EE9387C1E77CDEAD2798F1BD663A3401B9C7D9A1F6C1085026836EA96C5438050A97F23F3844ACB7FA901F8A8003C1AEA25B8A418D33C2954CE19F5E0C0FF34A5639AB79040856283D95CBE2A80EE299BC5815C4CE";
const ZCID_30: &str = "D3206129DD158CCFD00372B6F2B20758EAC7BAE8A13373EE12EEBF7C47967DACC2C4D9DD87CB82A560CA0021A8651670A011048F759F856B94A501B3EFB870731D8770E44FEA64215FC21F165DB6BA854CA44176F083429D1C486408658D435C";
const ENCRYPT_KEY: &str = "131151D28D5779C7465EE458C92E82B5";
const PAYLOAD: &str = r#"{"computer_name":"zalor-host","imei":"6c1f0b4e-3b1a-4d2e-9f00-1234567890ab-e46d793d3452b8cf74f4f732629a5f61","language":"vi","ts":1733400000000}"#;
const PARAMS: &str = "8D0ahCjr3GvYb2MBSwbLhuxr/RMyWq3LFIf7AcKQ8jqAVmY34sAHeIbr7d0kFXA/JCSie8CopjP+BVryqzVnRHz1ta+rBrs0LGTU7tIpghRTzTsoJoC0uSE7/2Pt7lKCNapWPCbsNRWTk+T8dqEu8Ge59ExeK2Nn+rSULKGE1El8EKK9UhWXy8YTAojuGYNpc9r73AuwjGKUalI/69DqPw==";

/// zca-js `ParamsEncryptor.createZcid` (`encodeAES(key, "type,imei,ts", "hex", true)`).
#[test]
fn zcid_per_type() {
    assert_eq!(zcid(ZpwType::Mac.code(), IMEI, TS), ZCID_23);
    assert_eq!(zcid(ZpwType::Windows.code(), IMEI, TS), ZCID_24);
    assert_eq!(zcid(ZpwType::Linux.code(), IMEI, TS), ZCID_25);
    assert_eq!(zcid(30, IMEI, TS), ZCID_30); // zca-js's web apiType
    assert_eq!(zcid(24, "x", 1), "EB1DC89AE8317D218CA557B70F43A6FB"); // one block
}

/// zca-js `ParamsEncryptor.createEncryptKey`.
#[test]
fn encrypt_key_derivation() {
    assert_eq!(derive_encrypt_key(ZCID_25, ZCID_EXT), ENCRYPT_KEY);
    assert_eq!(
        derive_encrypt_key("EB1DC89AE8317D218CA557B70F43A6FB", "a1b2c3"),
        "306564E5E1C9E3728A5BB63F775C1D18"
    );
    let pc = ParamCipher::new(25, IMEI, TS, ZCID_EXT).unwrap();
    assert_eq!(pc.zcid(), ZCID_25);
    assert_eq!(pc.zcid_ext(), ZCID_EXT);
    assert_eq!(pc.encrypt_key(), ENCRYPT_KEY);
}

/// zca-js `ParamsEncryptor.encodeAES(encryptKey, JSON, "base64", false)`.
#[test]
fn param_cipher_encrypt() {
    let pc = ParamCipher::new(25, IMEI, TS, ZCID_EXT).unwrap();
    assert_eq!(pc.encrypt(PAYLOAD), PARAMS);
    assert_eq!(pc.decrypt(PARAMS).unwrap(), PAYLOAD);
    // `json!` sorts keys (no `preserve_order`); these happen to be sorted already,
    // so the bytes match JSON.stringify.
    let v = json!({"computer_name": "zalor-host", "imei": IMEI, "language": "vi", "ts": TS});
    assert_eq!(pc.encrypt_json(&v).unwrap(), PARAMS);
}

/// zca-js `getSignKey("getlogininfo", {zcid, zcid_ext, enc_ver, params, type, client_version})`.
#[test]
fn signkey_getlogininfo() {
    let expected = "d81a9eba722dde8d36f23e705bab7959";
    let pc = ParamCipher::new(25, IMEI, TS, ZCID_EXT).unwrap();
    let params = pc.request_params("getlogininfo", PAYLOAD, ZpwType::Linux.code(), ZPW_VER);
    let keys: Vec<_> = params.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        keys,
        [
            "zcid",
            "zcid_ext",
            "enc_ver",
            "params",
            "type",
            "client_version",
            "signkey"
        ]
    );
    assert_eq!(params[3].1, PARAMS);
    assert_eq!(params[6].1, expected);
    // Order of input pairs does not matter.
    let rev = [
        ("client_version", "698"),
        ("type", "25"),
        ("params", PARAMS),
        ("enc_ver", "v2"),
        ("zcid_ext", ZCID_EXT),
        ("zcid", ZCID_25),
    ];
    assert_eq!(signkey("getlogininfo", rev), expected);
}

/// zca-js `getSignKey("getserverinfo", …)` on the plain getServerInfo params,
/// numbers concatenated as JS would.
#[test]
fn signkey_getserverinfo() {
    let params = [
        ("imei", IMEI),
        ("type", "25"),
        ("client_version", "698"),
        ("computer_name", "zalor-host"),
        ("sp_mtn", "-1"),
        ("bkt", "-1"),
    ];
    assert_eq!(
        signkey("getserverinfo", params),
        "dd37eab2f62bbafa2d7fd6e40cb5b1e1"
    );
}

/// zca-js `decryptResp(enk, data)`: the per-request key decrypts the
/// URL-encoded getLoginInfo response.
#[test]
fn param_cipher_response() {
    let enc = "v3mJNYsJasrtwmQF%2Bl6t18ccwhEPdrgMNzyXSEoZlS%2B%2Fje01EaB6G3%2BZs9gg8uKZGPytN1kDbfy0WKo%2B6WW%2F33In%2F%2FNNKbvkLpsNhaFeULvi5T2W1YjRl0kgrrDDc%2FsMZnOqbnc7eOVjhf%2BOSLII2g%3D%3D";
    let pc = ParamCipher::new(25, IMEI, TS, ZCID_EXT).unwrap();
    let plain = r#"{"uid":"1234567890123456789","zpw_enk":"AAECAwQFBgcICQoLDA0ODw==","zpw_ws":["wss://ws1-msg.chat.zalo.me"]}"#;
    assert_eq!(pc.decrypt(enc).unwrap(), plain);
    // Not an envelope, so decode_response returns the decrypted object whole.
    let body = format!(r#"{{"error_code":0,"error_message":"","data":"{enc}"}}"#);
    let v = pc.decode_response(body.as_bytes()).unwrap();
    assert_eq!(v["zpw_enk"], "AAECAwQFBgcICQoLDA0ODw==");
    assert_eq!(v["uid"], "1234567890123456789");
}

const ENK16: &str = "AAECAwQFBgcICQoLDA0ODw==";
const ENK32: &str = "Hx4dHBsaGRgXFhUUExIREA8ODQwLCgkIBwYFBAMCAQA=";
const SESSION_PLAIN: &str = r#"{"avatar_size":160,"imei":"6c1f0b4e-3b1a-4d2e-9f00-1234567890ab-e46d793d3452b8cf74f4f732629a5f61"}"#;

/// zca-js `encodeAES(secretKey, data)` / `decodeAES`.
#[test]
fn session_encrypt_16_and_32() {
    let s16 = SessionCipher::from_enk(ENK16).unwrap();
    let s32 = SessionCipher::from_enk(ENK32).unwrap();
    let e16 = "O+oemxCJnVF4mVps2A9hOoSSsbwsVfW/i3+1kM4ZxxR6RqKqbV8PL6xPH1jmy3LuurSTttj0LcTcfEVcdrKdh9QdLgP6C3/7YOORq+fYls/RJYrXpd7Q7dvlk3Vrdvj65gRmYcmp7/x67obP2PN2UA==";
    let e32 = "9tvd+uKdZF9ECpegMVHSNuv2MlF0qTZilWJR4c67/hApifRrCYbYiY1AeMteCGUJYx1TGSHh7UewcYcXJgyJYlxfSl2JXWr3X6UO7gWFWoE62g/E5tj5M7cgi2Y5RLGF7zElIX1hzHOzW74mS8BzZg==";
    assert_eq!(s16.key_len(), 16);
    assert_eq!(s32.key_len(), 32);
    assert_eq!(s16.encrypt(SESSION_PLAIN), e16);
    assert_eq!(s32.encrypt(SESSION_PLAIN), e32);
    assert_eq!(s16.decrypt(e16).unwrap(), SESSION_PLAIN);
    assert_eq!(s32.decrypt(e32).unwrap(), SESSION_PLAIN);
}

/// zca-js `handleZaloResponse`: outer envelope, URL-encoded encrypted `data`,
/// inner envelope.
#[test]
fn session_response() {
    let body = r#"{"error_code":0,"error_message":"Successful.","data":"xM8stAIW28htiNwUylMQII%2BZEcy5PtoJNUEwlHjMVSjutauKPhispl7C2vGZCv5VkQsAVxmAHmy96QbUU0rfE15z3s%2BRSYwqIYhgaTD6GLPEUP8LK3yzfQx5jc6C2MXUPRBOakR8R4rFbgU1lJcVsw%3D%3D"}"#;
    let s = SessionCipher::from_enk(ENK16).unwrap();
    let data = s.decode_response(body.as_bytes()).unwrap();
    assert_eq!(
        data,
        json!({"uid": "1234567890123456789", "name": "Nguyễn Văn A"})
    );
}

const WS_KEY: &str = "ABEiM0RVZneImaq7zN3u/wARIjNEVWZ3iJmqu8zd7v8=";
const WS_EVENT: &str =
    r#"{"data":{"msgs":[{"msgId":"7000000000000000001","content":"xin chào"}]}}"#;

fn event() -> Value {
    serde_json::from_str(WS_EVENT).unwrap()
}

/// zca-js `decodeEventData` for each `encrypt` type (zlib and gzip containers).
#[test]
fn ws_decode_data() {
    let key = CipherKey::from_base64(WS_KEY).unwrap();
    let cases = [
        (
            Encrypt::Base64Inflate,
            "eJyrVkpJLElUsqpWyi1OL1ayigYzPFOUrJTMDdCBoZKOUnJ+XklqXomSlVJFZp5CcsbhBflKtbG1tQASERY0",
        ),
        (
            Encrypt::Base64Inflate,
            "H4sIAAAAAAAAA6tWSkksSVSyqlbKLU4vVrKKBjM8U5SslMwN0IGhko5Scn5eSWpeiZKVUkVmnkJyxuEF+Uq1sbW1AGCowN5JAAAA",
        ),
        (
            Encrypt::AesGcmInflate,
            "oKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr%2FJQhMF0By6yJDXEOlPWXi7MJ388cSSE2O%2BP%2Fz9P1zDX9%2FhNbcmr4wNpIBL6BfUCLvIoqi5z2gwq5Hb%2BpEG55LCUuyVxOdBgsYChNkVuuwF",
        ),
        (
            Encrypt::AesGcmInflate,
            "oKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr%2BuVbBTmlWWgcRmEenPPRrdMp3coT2DDthEGbr23OExWf0ni8SoZ0fBo0CsxAz7%2FKcz9tzuc0QbWFaoG4buuxPlSSkUCLUv1s%2BAVtBFLcuNdDZUoxqy%2BWRl7x3r",
        ),
        (
            Encrypt::AesGcm,
            "oKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr%2FK%2FNwy7jS0u79H18ziBxSuPVRUmoTJCZMwkRLH3%2B1S%2FWGDd%2FlI1tZjHSLuimKDtNWYBybSQkfrbgZU2Pt%2Bn4Y3lF%2B0Bz%2BSVfv9fOHcUpE9l7g%2FYcPbAyyjvA%3D%3D",
        ),
    ];
    for (enc, data) in cases {
        let got = ws::decode_data(enc, &Value::String(data.into()), Some(&key)).unwrap();
        assert_eq!(got, event(), "{enc:?}");
    }
    // AES-128-GCM key.
    let k128 = CipherKey::from_base64("ABEiM0RVZneImaq7zN3u/w==").unwrap();
    let d = "oKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr%2FNXIo6aPX7%2Bjk7uwDSPu5lNEDtkhbGq%2BUFHb7jVNlu9E6IRPaBXjtkc24wOrwnMWgspr1%2Bj8Hi9bK5jbykOLQv4tObEXSrx9Ud73Jpnn23aW7xaV84vIVeZw%3D%3D";
    assert_eq!(
        ws::decode_data(Encrypt::AesGcm, &Value::String(d.into()), Some(&k128)).unwrap(),
        event()
    );
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// zca-js `sendWs` framing (`setUint8(0)`, `setInt32(1, cmd, LE)`, `setInt8(3)`).
#[test]
fn ws_frames() {
    let ping = unhex("010200017b226576656e744964223a313733333430303030303030307d");
    assert_eq!(Frame::ping(TS).encode(), ping);
    let f = Frame::decode(&ping).unwrap();
    assert_eq!((f.version, f.cmd, f.sub_cmd), (1, cmd::PING, 1));

    let auth = Frame::decode(&unhex("010100017b226b6579223a22414245694d3052565a6e65496d6171377a4e33752f774152496a4e4556575a33694a6d7175387a643776383d222c22656e6372797074223a302c226572726f725f636f6465223a302c2264617461223a7b226374726c5f71436d6473223a5b5d7d7d")).unwrap();
    assert_eq!(auth.cmd, cmd::AUTHEN);
    let key = ws::cipher_key_from_auth(&auth).unwrap();
    let auth_payload = auth.parse_payload().unwrap();
    assert_eq!(
        auth_payload.decode_data(Some(&key)).unwrap(),
        json!({"ctrl_qCmds": []})
    );

    let push = Frame::decode(&unhex("01f501007b22656e6372797074223a322c2264617461223a226f4b47696f36536c7071656f71617172724b32757237437873724f3074626133754c6d367537793976722532464a51684d4630427936794a4458454f6c50575869374d4a33383863535345324f253242502532467a3950317a445839253246684e62636d7234774e7049424c36426655434c76496f7169357a3267777135486225324270454735354c4355757956784f644267735943684e6b5675757746227d")).unwrap();
    assert_eq!((push.cmd, push.sub_cmd), (cmd::PUSH_MSG_1_1, 0));
    let p = push.parse_payload().unwrap();
    assert_eq!(p.encrypt, Some(2));
    assert_eq!(p.decode_data(Some(&key)).unwrap(), event());
}
