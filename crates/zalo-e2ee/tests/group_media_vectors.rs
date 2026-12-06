//! Known-answer tests against the group (sender key) and attachment ciphers of Zalo PC's
//! renderer bundle, run in Node by `gen_group_media_vectors.js` (only the bytes are committed).

use serde_json::Value;
use zalo_e2ee::Error;
use zalo_e2ee::group::{SenderKeyRecord, SenderKeyState, envelope, parse_envelope};
use zalo_e2ee::media::{self, MediaKey, MediaMode};
use zalo_sync::keys::{KeyPair, PrivateKey};

fn vectors() -> Value {
    serde_json::from_str(include_str!("group_media_vectors.json")).expect("valid JSON")
}

fn hex(v: &Value) -> Vec<u8> {
    let s = v.as_str().expect("hex string");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn sender_key_distribution_matches_zalo() {
    let v = vectors();
    let g = &v["group"];
    let signing = KeyPair::from_private(PrivateKey::from_bytes(&hex(&g["signing_priv"])).unwrap());
    assert_eq!(signing.public.to_bytes().to_vec(), hex(&g["signing_pub"]));
    let chain: [u8; 32] = hex(&g["chain_key"]).try_into().unwrap();
    let key_id = u32::try_from(g["key_id"].as_u64().unwrap()).unwrap();
    let mut ours = SenderKeyState::own(key_id, 0, chain, &signing);
    // The distribution message is byte for byte Zalo's (0x33 || proto).
    assert_eq!(ours.distribution(), hex(&g["distribution"]));
    // Each message matches up to the signature (XEdDSA draws randomness), and Zalo's
    // signatures verify under our check.
    let mut theirs = SenderKeyState::from_distribution(&hex(&g["distribution"])).unwrap();
    for m in g["messages"].as_array().unwrap() {
        let zalo = hex(&m["message"]);
        let mine = ours
            .encrypt(
                &mut rand_core::OsRng,
                m["text"].as_str().unwrap().as_bytes(),
            )
            .unwrap();
        assert_eq!(mine[..mine.len() - 64], zalo[..zalo.len() - 64]);
        assert_eq!(
            theirs.decrypt(&mine).unwrap(),
            m["text"].as_str().unwrap().as_bytes()
        );
    }
}

#[test]
fn zalo_group_messages_decrypt_out_of_order() {
    let v = vectors();
    let g = &v["group"];
    let mut record = SenderKeyRecord::default();
    record.add(SenderKeyState::from_distribution(&hex(&g["distribution"])).unwrap());
    let msgs = g["messages"].as_array().unwrap();
    for i in [2, 0, 3, 1] {
        let env = envelope(&hex(&msgs[i]["message"]));
        let plain = record.decrypt(&parse_envelope(&env).unwrap()).unwrap();
        assert_eq!(plain, msgs[i]["text"].as_str().unwrap().as_bytes());
    }
    // PC decrypts a message whose signature was altered; zalor refuses it.
    assert!(g["pc_accepts_tampered_signature"].as_bool().unwrap());
    assert_eq!(
        record.decrypt(&hex(&g["tampered"])).unwrap_err(),
        Error::BadSignature
    );
}

#[test]
fn attachments_match_zalo() {
    let v = vectors();
    for m in v["media"].as_array().unwrap() {
        let mode = match m["type"].as_str().unwrap() {
            "linear" => MediaMode::Linear,
            _ => MediaMode::BlockByBlock,
        };
        let key = MediaKey::from_base64(mode, m["e2esession"].as_str().unwrap()).unwrap();
        assert_eq!(key.to_base64(), m["e2esession"].as_str().unwrap());
        let plain = hex(&m["plain"]);
        assert_eq!(media::decrypt(&key, &hex(&m["cipher"])).unwrap(), plain);
        if mode == MediaMode::BlockByBlock {
            // Zalo's quirk, reproduced: the partial last block is not encrypted.
            let c = hex(&m["cipher"]);
            let tail = plain.len() % media::BLOCK_SIZE;
            assert_eq!(c[c.len() - tail..], plain[plain.len() - tail..]);
        } else {
            let mut bad = hex(&m["cipher"]);
            if let Some(b) = bad.first_mut() {
                *b ^= 1;
                assert_eq!(media::decrypt(&key, &bad).unwrap_err(), Error::BadMac);
            }
        }
    }
}
