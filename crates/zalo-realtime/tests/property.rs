//! Random and truncated frames must be classified or ignored, never panic.

use serde_json::{Value, json};
use zalo_realtime::Frame;
use zalo_realtime::event::{classify, decode_events};

/// Deterministic pseudo-random bytes (xorshift with a fixed seed).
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

/// A JSON value shaped by the bytes of `r`, with the keys events carry.
fn value(r: &mut std::vec::IntoIter<u8>, depth: u8) -> Value {
    const KEYS: [&str; 24] = [
        "data",
        "msgs",
        "groupMsgs",
        "controls",
        "content",
        "msgId",
        "uidFrom",
        "idTo",
        "msgType",
        "actions",
        "reacts",
        "reactGroups",
        "delivereds",
        "seens",
        "groupSeens",
        "act",
        "act_type",
        "lastMsgId",
        "queue",
        "error_code",
        "typing",
        "settings",
        "ts",
        "uid",
    ];
    let b = r.next().unwrap_or(0);
    match b % if depth > 4 { 5 } else { 8 } {
        0 => Value::Null,
        1 => json!(b),
        2 => json!(u64::MAX - u64::from(b)),
        3 => json!(format!("{b}é_{}", b.wrapping_mul(7))),
        4 => json!("{\\\"msgId\\\":-1}"),
        5 => Value::Array((0..b % 4).map(|_| value(r, depth + 1)).collect()),
        _ => Value::Object(
            (0..b % 7)
                .map(|_| {
                    let k = KEYS[usize::from(r.next().unwrap_or(0)) % KEYS.len()];
                    (k.to_owned(), value(r, depth + 1))
                })
                .collect(),
        ),
    }
}

#[test]
fn classify_any_json() {
    let cmds = [
        1, 2, 501, 502, 510, 511, 521, 522, 601, 602, 603, 610, 611, 612, 3000,
    ];
    for seed in 0..6000u64 {
        let mut r = noise(seed, 600).into_iter();
        let cmd = cmds[usize::try_from(seed).unwrap() % cmds.len()];
        let _ = classify(cmd, u8::try_from(seed % 3).unwrap(), value(&mut r, 0));
    }
}

#[test]
fn decode_any_payload() {
    for seed in 0..3000u64 {
        let payload = noise(seed, usize::try_from(seed % 120).unwrap());
        let cmd = u16::try_from(500 + seed % 120).unwrap();
        let _ = decode_events(&Frame::new(cmd, 0, payload.clone()), None);
        let mut json = br#"{"error_code":0,"encrypt":2,"data":""#.to_vec();
        json.extend(payload.iter().map(|b| b'A' + b % 26));
        json.extend_from_slice(b"\"}");
        let _ = decode_events(&Frame::new(cmd, 0, json), None);
    }
}
