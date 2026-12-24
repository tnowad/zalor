//! Random and truncated input to the parsers of peer data must give errors, never panics.

use rand_core::OsRng;
use serde_json::json;
use zalo_e2ee::group::{self, SenderKeyState};
use zalo_e2ee::{protocol, wire};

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

/// Truncations, byte flips and noise made from `good`.
fn mangled(good: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    (0..good.len().min(600))
        .map(|end| good[..end].to_vec())
        .chain((0..200u64).map(|seed| {
            let mut bad = good.to_vec();
            let r = noise(seed, 12);
            for c in r.chunks(3).take(1 + usize::from(r[0] % 4)) {
                if let Some(b) =
                    bad.get_mut(usize::from(u16::from_le_bytes([c[0], c[1]])) % good.len().max(1))
                {
                    *b = c[2];
                }
            }
            bad
        }))
        .chain((0..100u64).map(|seed| noise(seed, usize::try_from(seed % 200).unwrap())))
}

#[test]
fn sender_key_messages_and_distributions() {
    let mut theirs = SenderKeyState::generate(&mut OsRng);
    let distribution = theirs.distribution();
    let ours = SenderKeyState::from_distribution(&distribution).unwrap();
    let message = theirs.encrypt(&mut OsRng, b"hello").unwrap();
    for bad in mangled(&distribution) {
        let _ = SenderKeyState::from_distribution(&bad);
    }
    for bad in mangled(&message) {
        let _ = ours.clone().decrypt(&bad);
        let _ = group::message_key_id(&bad);
    }
    for bad in mangled(group::envelope(&message).as_bytes()) {
        let _ = group::parse_envelope(&String::from_utf8_lossy(&bad));
    }
}

#[test]
fn wire_messages_and_server_answers() {
    let good = [0x33u8; 96];
    for bad in mangled(&good) {
        let _ = wire::WhisperMessage::parse(&bad);
        let _ = wire::PreKeyMessage::parse(&bad);
        let text = String::from_utf8_lossy(&bad);
        let _ = wire::Envelope::from_base64(&text);
        let _ = protocol::parse_init_plaintext(&bad);
        let value = json!({"error_code": 0, "data": text, "userId": text});
        let _ = protocol::parse_submit_bundle(&value);
        let _ = protocol::parse_key_id(&value);
        let _ = protocol::parse_bundle_item(&value);
        let _ = protocol::parse_unsupported(&value, "1");
        let _ = protocol::parse_list_user_e2ee(&value);
    }
}
