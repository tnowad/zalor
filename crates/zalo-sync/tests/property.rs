//! Random and truncated input to the Sync V2 parsers must give errors, never panics.

use zalo_sync::keys::KeyPair;
use zalo_sync::sync::{self, SessionRecord};
use zalo_sync::{chunks, history, trust};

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
        .chain((0..1500u64).map(|seed| {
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
        .chain((0..500u64).map(|seed| noise(seed, usize::try_from(seed % 200).unwrap())))
}

#[test]
fn chunk_files_and_payloads() {
    let mut file = Vec::new();
    for part in [b"first chunk".as_slice(), b"second"] {
        file.extend_from_slice(&u32::try_from(part.len()).unwrap().to_le_bytes());
        file.extend_from_slice(part);
    }
    for bad in mangled(&file) {
        let _ = chunks::split_chunks(&bad);
    }
    let compressed = history::compress(&b"zalor ".repeat(100));
    for bad in mangled(&compressed) {
        let _ = history::decompress(&bad);
        let _ = history::decode_conversation_chunk(&bad);
        let _ = history::decode_message_chunk(&bad);
        let _ = history::parse_conversation_chunk(&bad);
        let _ = history::parse_message_chunk(&bad);
    }
}

#[test]
fn keys_records_and_ciphertexts() {
    let identity = KeyPair::generate(&mut rand_core::OsRng);
    let ephemeral = KeyPair::generate(&mut rand_core::OsRng);
    let record = [7u8; 128];
    for bad in mangled(&record) {
        let _ = SessionRecord::from_bytes(&bad);
        let _ = sync::decrypt_metadata(&bad, &identity, &ephemeral.private);
        let _ = trust::verify_device_list(&bad, &identity.public);
    }
}

#[test]
fn linking_qr_text() {
    for bad in mangled(b"Z1@1@abcdefghijklmnopqrstuvwxyzABCDEFGHIJ0123456789!#$%") {
        let _ = trust::LinkingQr::parse(&String::from_utf8_lossy(&bad));
    }
    for seed in 0..2000 {
        let body = String::from_utf8_lossy(&noise(seed, 90)).into_owned();
        let _ = trust::LinkingQr::parse(&format!("Z1@1@{body}"));
    }
}
