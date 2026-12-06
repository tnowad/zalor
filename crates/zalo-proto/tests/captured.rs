//! Checks against a real Zalo Web capture (session `web-1`, redact mode).
//!
//! Fixtures: `tests/fixtures/captured/web-1/`, written by
//! `tools/capture/to_fixtures convert` (`ws_headers.jsonl`) plus `ws_shapes.jsonl`
//! (per-frame payload structure: key names and value types only, no values).
//! In `ws_shapes.jsonl` a value is a type tag: `int`, `float`, `bool`, `null`,
//! `str`, `digits` (a decimal string), `str+redacted`, `{"$json": shape}` (a
//! string holding JSON), an array of the distinct element shapes, or
//! `<redacted:CATEGORY:000000000000>` for a value the capture redacted (all-zero
//! HMAC: a tag, not a placeholder of a real value).
//! Findings: `docs/re/capture-2026-12-06-web-1-ws.md`.
//!
//! The fixtures hold no secrets, but they are not committed everywhere; every
//! test skips with a message when they are absent.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Map, Value, json};
use zalo_proto::ws::{
    self, CipherKey, Encrypt, Frame, Inbound, Payload, QueueId, WsError, cmd, queue, sub_cmd,
};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/captured/web-1")
}

/// Records of a fixture file, or `None` (with a message) when it is absent.
fn load(name: &str) -> Option<Vec<Value>> {
    let path = fixture_dir().join(name);
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!(
            "skipping: captured fixture {} not found (run tools/capture/to_fixtures convert)",
            path.display()
        );
        return None;
    };
    Some(
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("fixture line is JSON"))
            .collect(),
    )
}

fn unhex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn int(v: &Value, k: &str) -> i64 {
    v[k].as_i64()
        .unwrap_or_else(|| panic!("{k} is not an integer in {v}"))
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str()
        .unwrap_or_else(|| panic!("{k} is not a string in {v}"))
}

/// `(dir, cmd, subCmd)` → count, as captured.
const EXPECTED_PAIRS: &[(&str, u16, u8, usize)] = &[
    ("in", 1, 1, 1),
    ("in", 2, 1, 1),
    ("out", 2, 1, 1),
    ("in", 4, 1, 4),
    ("out", 4, 1, 4),
    ("in", 504, 0, 2),
    ("in", 510, 1, 1),
    ("out", 510, 1, 1),
    ("in", 511, 1, 1),
    ("out", 511, 1, 1),
    ("in", 515, 0, 1),
    ("out", 515, 0, 1),
    ("in", 517, 0, 1),
    ("out", 517, 0, 1),
    ("in", 518, 0, 1),
    ("out", 518, 0, 1),
    ("in", 521, 0, 2),
    ("in", 522, 0, 6),
    ("in", 537, 0, 1),
    ("out", 537, 0, 1),
    ("in", 540, 0, 1),
    ("out", 540, 0, 1),
    ("in", 541, 0, 2),
    ("out", 541, 0, 2),
    ("in", 543, 0, 2),
    ("out", 543, 0, 2),
    ("in", 544, 1, 1),
    ("in", 545, 1, 1),
    ("out", 545, 1, 1),
    ("in", 563, 0, 1),
    ("out", 563, 0, 1),
    ("in", 590, 0, 3),
    ("out", 590, 0, 3),
    ("in", 591, 0, 3),
    ("out", 591, 0, 3),
    ("in", 601, 0, 38),
    ("in", 603, 1, 1),
    ("out", 603, 1, 1),
    ("in", 610, 1, 1),
    ("out", 610, 1, 1),
    ("in", 611, 1, 1),
    ("out", 611, 1, 1),
    ("in", 621, 0, 1),
];

/// Every captured 4-byte header parses with `Frame::decode`, re-encodes to the
/// same bytes, and agrees with the capture's own header parse.
#[test]
fn ws_headers_decode() {
    let Some(recs) = load("ws_headers.jsonl") else {
        return;
    };
    assert_eq!(recs.len(), 105);
    let mut pairs: BTreeMap<(String, u16, u8), usize> = BTreeMap::new();
    for r in &recs {
        let head = unhex(str_of(r, "header_hex"));
        assert_eq!(head.len(), ws::HEADER_LEN);
        let f = Frame::decode(&head).expect("4-byte header decodes");
        assert_eq!(i64::from(f.version), int(r, "version"));
        assert_eq!(i64::from(f.cmd), int(r, "cmd"));
        assert_eq!(i64::from(f.sub_cmd), int(r, "sub_cmd"));
        assert!(f.payload.is_empty());
        assert_eq!(
            f.version,
            ws::FRAME_VERSION,
            "only version 1 is on the wire"
        );
        assert_eq!(Frame::new(f.cmd, f.sub_cmd, Vec::new()).encode(), head);
        // Every frame, both directions, has a payload after the header.
        assert!(int(r, "len") > 4, "{r}");
        *pairs
            .entry((str_of(r, "dir").to_owned(), f.cmd, f.sub_cmd))
            .or_default() += 1;
    }
    let expected: BTreeMap<_, _> = EXPECTED_PAIRS
        .iter()
        .map(|&(d, c, s, n)| ((d.to_owned(), c, s), n))
        .collect();
    assert_eq!(pairs, expected);
}

/// What the capture's decoder saw per inbound frame: encrypt types, codec and
/// stage, plus ordering facts (AUTHEN first, ping right after).
#[test]
fn ws_decode_status() {
    let Some(recs) = load("ws_headers.jsonl") else {
        return;
    };
    let first_in = recs.iter().find(|r| r["dir"] == "in").unwrap();
    assert_eq!(int(first_in, "cmd"), i64::from(cmd::AUTHEN));
    assert_eq!(int(first_in, "encrypt"), 2, "AUTHEN data is itself AES-GCM");
    let first_out = recs.iter().find(|r| r["dir"] == "out").unwrap();
    assert_eq!(int(first_out, "cmd"), i64::from(cmd::PING));

    let mut seen_encrypt = BTreeSet::new();
    for r in recs.iter().filter(|r| r["dir"] == "in") {
        assert_eq!(r["decode_ok"], Value::Bool(true), "{r}");
        assert!(r["decode_error"].is_null());
        let stage = str_of(r, "decode_stage");
        match r["encrypt"].as_i64() {
            None => {
                // Ping/pong replies carry no envelope at all.
                assert_eq!(stage, "no-data");
                assert!(
                    [cmd::PING, cmd::PING_ACTIVE].contains(&u16::try_from(int(r, "cmd")).unwrap())
                );
            }
            Some(0) => assert_eq!(stage, "inline"),
            Some(e) => {
                let enc = Encrypt::from_code(e).expect("encrypt 0..=3");
                assert!(matches!(
                    enc,
                    Encrypt::Base64Inflate | Encrypt::AesGcmInflate
                ));
                assert_eq!(stage, "decoded");
                // The server compresses with gzip (1f 8b), not zlib.
                assert_eq!(str_of(r, "codec"), "gzip");
            }
        }
        seen_encrypt.insert(r["encrypt"].as_i64());
    }
    // encrypt 3 (AES-GCM without inflate) never appeared.
    assert_eq!(
        seen_encrypt,
        BTreeSet::from([None, Some(0), Some(1), Some(2)])
    );
}

/// Placeholder JSON for a shape: the same structure with dummy values.
fn synth(shape: &Value) -> Value {
    match shape {
        Value::String(s) => match s.as_str() {
            "int" => Value::from(0),
            "float" => Value::from(0.5),
            "bool" => Value::Bool(false),
            "null" => Value::Null,
            "digits" => Value::from("0"),
            _ => Value::from(""),
        },
        Value::Array(items) => Value::Array(items.iter().take(1).map(synth).collect()),
        Value::Object(m) if m.len() == 1 && m.contains_key("$json") => {
            Value::from(synth(&m["$json"]).to_string())
        }
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| (k.clone(), synth(v)))
                .collect::<Map<_, _>>(),
        ),
        other => panic!("bad shape {other}"),
    }
}

fn keys(v: &Value) -> BTreeSet<&str> {
    v.as_object()
        .unwrap_or_else(|| panic!("not an object: {v}"))
        .keys()
        .map(String::as_str)
        .collect()
}

/// A shape's type tag, with `<redacted:CAT:000000000000>` shortened to `redacted:CAT`.
fn tag(v: &Value) -> String {
    let s = v.as_str().unwrap_or_else(|| panic!("not a type tag: {v}"));
    match s
        .strip_prefix("<redacted:")
        .and_then(|r| r.strip_suffix(":000000000000>"))
    {
        Some(cat) => format!("redacted:{cat}"),
        None => s.to_owned(),
    }
}

fn has_fields(obj: &Value, fields: &[(&str, &str)]) {
    for (k, ty) in fields {
        assert_eq!(tag(&obj[*k]), *ty, "{k} in {obj}");
    }
}

/// Envelope structure of every frame, and how `Payload` handles it.
#[test]
fn ws_payload_envelopes() {
    let Some(recs) = load("ws_shapes.jsonl") else {
        return;
    };
    let envelope = BTreeSet::from(["error_code", "error_message", "encrypt", "data"]);
    for r in &recs {
        let c = u16::try_from(int(r, "cmd")).unwrap();
        let p = &r["payload"];
        match (str_of(r, "dir"), c) {
            (_, cmd::PING) => assert_eq!(keys(p), BTreeSet::from(["eventId"])),
            ("out", cmd::PING_ACTIVE) => assert_eq!(keys(p), BTreeSet::from(["at", "reqId"])),
            ("in", cmd::PING_ACTIVE) => assert!(keys(p).is_empty()),
            ("in", cmd::AUTHEN) => {
                let mut k = envelope.clone();
                k.insert("key");
                assert_eq!(keys(p), k);
                assert_eq!(tag(&p["key"]), "redacted:secret");
            }
            ("in", _) => assert_eq!(keys(p), envelope, "cmd {c}"),
            // Every other request carries a top-level reqId, echoed in the reply.
            _ => assert_eq!(p["reqId"], "str", "cmd {c}"),
        }
        if r["dir"] == "in" && keys(p).contains("encrypt") {
            let payload: Payload =
                serde_json::from_value(synth(p)).expect("envelope parses as Payload");
            assert_eq!(payload.error_code, Some(0));
            // Every decrypted/inflated body is again {error_code, error_message, data}.
            if let Some(d) = r["decoded"].as_object() {
                let inner: BTreeSet<&str> = d.keys().map(String::as_str).collect();
                assert_eq!(
                    inner,
                    BTreeSet::from(["error_code", "error_message", "data"])
                );
            }
        }
    }
}

/// The pong is the bare `{"eventId":N}` that was sent, with no envelope:
/// `Payload::decode_data` rejects it, so realtime code must match cmd 2 first.
#[test]
fn ws_pong_has_no_envelope() {
    let Some(recs) = load("ws_shapes.jsonl") else {
        return;
    };
    let reply = recs
        .iter()
        .find(|r| r["dir"] == "in" && r["cmd"] == cmd::PING)
        .unwrap();
    let sent_frame = Frame::ping(1_796_000_000_000);
    let sent: Value = serde_json::from_slice(&sent_frame.payload).unwrap();
    assert_eq!(keys(&sent), keys(&reply["payload"]));
    let parsed = Frame::new(
        cmd::PING,
        sub_cmd::KEEP_CONNECTION,
        sent_frame.payload.clone(),
    )
    .parse_payload()
    .unwrap();
    assert!(matches!(
        parsed.decode_data(None),
        Err(WsError::UnsupportedEncrypt(None))
    ));
    // ... while the full inbound path returns it bare.
    let pong = Frame::new(
        cmd::PING,
        sub_cmd::KEEP_CONNECTION,
        sent_frame.payload.clone(),
    );
    assert_eq!(
        ws::decode_inbound(&pong, None).unwrap(),
        Inbound::Bare(sent)
    );
    // cmd 4 goes out with subCmd 1, not KEEP_ACTIVE (2); the reply is a bare {}.
    for r in recs.iter().filter(|r| r["cmd"] == cmd::PING_ACTIVE) {
        assert_eq!(int(r, "sub_cmd"), i64::from(sub_cmd::PING_ACTIVE_WIRE));
        if r["dir"] == "out" {
            let ours: Value =
                serde_json::from_slice(&Frame::keep_active(1, "abcde").payload).unwrap();
            assert_eq!(keys(&ours), keys(&r["payload"]));
        } else {
            let reply = Frame::new(cmd::PING_ACTIVE, 1, b"{}".to_vec());
            assert_eq!(
                ws::decode_inbound(&reply, None).unwrap(),
                Inbound::Bare(json!({}))
            );
        }
    }
}

/// encrypt 0 (cmd 537): `data` is a JSON *string* holding a second envelope;
/// `decode_data` returns it unparsed.
#[test]
fn ws_encrypt0_data_is_json_string() {
    let Some(recs) = load("ws_shapes.jsonl") else {
        return;
    };
    let r = recs
        .iter()
        .find(|r| r["dir"] == "in" && r["cmd"] == 537)
        .unwrap();
    let inner = &r["payload"]["data"]["$json"];
    assert_eq!(
        keys(inner),
        BTreeSet::from(["error_code", "error_message", "data"])
    );
    let payload: Payload = serde_json::from_value(synth(&r["payload"])).unwrap();
    assert_eq!(payload.encrypt, Some(0));
    let data = payload.decode_data(None).unwrap();
    let text = data.as_str().expect("data stays a string");
    let parsed: Value = serde_json::from_str(text).unwrap();
    assert!(parsed["data"]["actions"].is_array());
    // `decode_json` parses the string; `decode_inbound` also strips the inner envelope.
    assert_eq!(payload.decode_json(None).unwrap(), parsed);
    let frame = Frame::json(537, 0, &synth(&r["payload"])).unwrap();
    let Inbound::Data(d) = ws::decode_inbound(&frame, None).unwrap() else {
        panic!("537 is an envelope")
    };
    assert_eq!(d, parsed["data"]);
    assert!(d["actions"][0]["threadId"].is_string());
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// Re-encode every inbound frame from its shape (with placeholder values) the
/// way the server did (encrypt type from `ws_headers.jsonl`, gzip, AES-128-GCM)
/// and check that `decode_inbound` gets back the inner envelope's `data`.
#[test]
fn ws_decode_inbound_matches_capture() {
    let (Some(shapes), Some(heads)) = (load("ws_shapes.jsonl"), load("ws_headers.jsonl")) else {
        return;
    };
    let encrypt_of: BTreeMap<i64, Option<i64>> = heads
        .iter()
        .filter(|r| r["dir"] == "in")
        .map(|r| (int(r, "frame"), r["encrypt"].as_i64()))
        .collect();
    let raw_key = [0x42u8; 16]; // the capture's key is 16 bytes (AES-128-GCM)
    let key = CipherKey::from_bytes(&raw_key).unwrap();
    let mut n = 0u8;
    for r in shapes.iter().filter(|r| r["dir"] == "in") {
        let c = u16::try_from(int(r, "cmd")).unwrap();
        let sc = u8::try_from(int(r, "sub_cmd")).unwrap();
        let payload = synth(&r["payload"]);
        let frame = match encrypt_of[&int(r, "frame")] {
            None => {
                let f = Frame::json(c, sc, &payload).unwrap();
                assert_eq!(
                    ws::decode_inbound(&f, None).unwrap(),
                    Inbound::Bare(payload)
                );
                n += 1;
                continue;
            }
            Some(0) => Frame::json(c, sc, &payload).unwrap(),
            Some(e) => {
                let inner = synth(&r["decoded"]);
                let z = gzip(inner.to_string().as_bytes());
                let data = if e == 1 {
                    B64.encode(&z)
                } else {
                    let iv = [n; 16];
                    B64.encode(key.encrypt(&iv, &[7; 16], &z))
                        .replace('+', "%2B")
                        .replace('/', "%2F")
                        .replace('=', "%3D")
                };
                let mut env = payload.clone();
                env["encrypt"] = json!(e);
                env["error_code"] = json!(0);
                env["data"] = Value::String(data);
                if c == cmd::AUTHEN {
                    env["key"] = json!(B64.encode(raw_key));
                }
                Frame::json(c, sc, &env).unwrap()
            }
        };
        let expected = match &r["decoded"] {
            Value::Null => {
                let inner: Value = serde_json::from_str(payload["data"].as_str().unwrap()).unwrap();
                inner["data"].clone()
            }
            d => synth(&d["data"]),
        };
        assert_eq!(
            ws::decode_inbound(&frame, Some(&key)).unwrap(),
            Inbound::Data(expected),
            "cmd {c}"
        );
        n += 1;
    }
    assert_eq!(n, 78);
}

/// A non-zero inner `error_code` is an error even when the outer one is 0.
#[test]
fn ws_inner_envelope_error() {
    let inner = json!({"error_code": 102, "error_message": "nope", "data": {"reqId": "a"}});
    let f = Frame::json(
        590,
        0,
        &json!({"error_code": 0, "error_message": "", "encrypt": 0, "data": inner.to_string()}),
    )
    .unwrap();
    assert!(matches!(
        ws::decode_inbound(&f, None),
        Err(WsError::Server { code: 102, .. })
    ));
    assert_eq!(
        ws::unwrap_inner(json!({"error_code": 0, "error_message": "", "data": [1]})).unwrap(),
        json!([1])
    );
    // Not an inner envelope: unchanged.
    let flat = json!({"reqId": "a", "err": 0, "ts": 1});
    assert_eq!(ws::unwrap_inner(flat.clone()).unwrap(), flat);
}

/// The AUTHEN queue lists and the eight pulls that followed them.
#[test]
fn ws_queue_pulls() {
    let Some(recs) = load("ws_shapes.jsonl") else {
        return;
    };
    let auth = &recs
        .iter()
        .find(|r| r["dir"] == "in" && r["cmd"] == cmd::AUTHEN)
        .unwrap()["decoded"]["data"];
    for k in ["qCmds", "ctrl_qCmds"] {
        assert_eq!(
            keys(&auth[k][0]),
            BTreeSet::from(["cmd", "subCmd", "queueName"])
        );
    }
    let captured: BTreeSet<QueueId> = queue::CAPTURED.into_iter().collect();
    for k in keys(&auth["bk_cmds"]) {
        let q = QueueId::parse(k).expect("bk_cmds key is <cmd>_<sub>");
        assert_eq!(q.to_string(), k);
        assert!(captured.contains(&q), "{k}");
    }
    let pull_keys = BTreeSet::from(["first", "reqId", "lastId", "preIds"]);
    let pulls: Vec<QueueId> = recs
        .iter()
        .filter(|r| r["dir"] == "out" && keys(&r["payload"]) == pull_keys)
        .map(|r| {
            QueueId::new(
                u16::try_from(int(r, "cmd")).unwrap(),
                u8::try_from(int(r, "sub_cmd")).unwrap(),
            )
        })
        .collect();
    assert_eq!(pulls, queue::CAPTURED);
    // Each pull is answered by the same (cmd, subCmd).
    for q in pulls {
        assert!(recs.iter().any(|r| r["dir"] == "in"
            && r["cmd"] == q.cmd
            && r["sub_cmd"] == q.sub_cmd
            && r["decoded"]["data"]["reqId"] == "str"));
    }
}

fn decoded_data(recs: &[Value], c: u16) -> Vec<&Value> {
    recs.iter()
        .filter(|r| r["dir"] == "in" && r["cmd"] == c)
        .map(|r| &r["decoded"]["data"])
        .collect()
}

/// Group message push (521): the fields a `Message` is built from.
#[test]
fn ws_group_message_shape() {
    let Some(recs) = load("ws_shapes.jsonl") else {
        return;
    };
    let pushes = decoded_data(&recs, cmd::PUSH_MSG_GROUP);
    assert_eq!(pushes.len(), 2);
    for d in pushes {
        assert_eq!(d["lastActionId"], "digits");
        assert_eq!(d["msgs"], Value::Array(vec![]));
        let m = &d["groupMsgs"][0];
        has_fields(
            m,
            &[
                ("actionId", "digits"),
                ("msgId", "digits"),
                ("cliMsgId", "digits"),
                ("msgType", "str"),
                ("uidFrom", "redacted:id"),
                ("idTo", "redacted:id"),
                ("dName", "redacted:name"),
                ("ts", "digits"),
                ("status", "int"),
                ("content", "redacted:text"),
                ("ttl", "int"),
                ("userId", "redacted:id"),
                ("cmd", "int"),
                ("st", "int"),
                ("at", "int"),
                ("realMsgId", "digits"),
            ],
        );
        assert!(m["propertyExt"]["ext"]["$json"].is_object());
        assert_eq!(m["paramsExt"]["countUnread"], "int");
        // Queue cursors ride along, keyed "<cmd>_<subCmd>".
        assert!(keys(&d["queueStatus"]).iter().all(|k| k.contains('_')));
    }
}

/// Delivery receipts (522) and clear-unread (504) pushes.
#[test]
fn ws_receipt_shapes() {
    let Some(recs) = load("ws_shapes.jsonl") else {
        return;
    };
    let receipts = decoded_data(&recs, cmd::PUSH_STATUS_GROUP);
    assert_eq!(receipts.len(), 6);
    for d in receipts {
        has_fields(
            &d["delivereds"][0],
            &[
                ("msgId", "digits"),
                ("seen", "int"),
                ("realMsgId", "digits"),
                ("groupId", "redacted:id"),
                ("mSTs", "int"),
            ],
        );
        assert_eq!(tag(&d["delivereds"][0]["deliveredUids"][0]), "redacted:id");
    }
    for d in decoded_data(&recs, cmd::CLEAR_UNREADS_1_1) {
        has_fields(
            &d["clearUnreads"][0],
            &[
                ("idTo", "redacted:id"),
                ("lastMsgId", "digits"),
                ("isGroup", "int"),
                ("type", "int"),
            ],
        );
    }
}

/// Control pushes (601) seen here are all sync-v2 progress; `content.data` is a
/// JSON string.
#[test]
fn ws_control_shape() {
    let Some(recs) = load("ws_shapes.jsonl") else {
        return;
    };
    let ctrl = decoded_data(&recs, cmd::CTRL_PUSH_CTRL);
    assert_eq!(ctrl.len(), 38);
    for d in ctrl {
        assert!(d["reacts"].is_array() && d["reactGroups"].is_array());
        for c in d["controls"].as_array().into_iter().flatten() {
            has_fields(c, &[("actionId", "digits"), ("controlId", "digits")]);
            assert!(c["content"]["data"]["$json"].is_object());
            assert_eq!(tag(&c["content"]["act_type"]), "redacted:text");
        }
    }
}
