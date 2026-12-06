//! Known-answer tests against Zalo PC's own libsignal build, run in Node by
//! `gen_vectors.js` (only the resulting bytes are committed). Each party's
//! random draws are replayed, so zalor must produce the same ciphertexts byte
//! for byte, and decrypt everything Zalo's build produced, in the same
//! (partly out-of-order) sequence.

#![allow(clippy::many_single_char_names)]

use std::collections::VecDeque;

use rand_core::{CryptoRng, RngCore};
use serde_json::Value;
use zalo_e2ee::identity::{
    LocalIdentity, OneTimePreKey, SignedPreKey, StoredKeyPair, zalo_pc_identity,
};
use zalo_e2ee::protocol::parse_bundle_item;
use zalo_e2ee::wire::{Envelope, PreKeyMessage, WhisperMessage};
use zalo_e2ee::{Address, E2eeStore, Error};
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey};

fn vectors() -> Value {
    serde_json::from_str(include_str!("vectors.json")).expect("valid JSON")
}

fn hex(v: &Value) -> Vec<u8> {
    let s = v.as_str().expect("hex string");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn pair(private: &Value) -> KeyPair {
    KeyPair::from_private(PrivateKey::from_bytes(&hex(private)).unwrap())
}

/// Serves the recorded draws of one party, in order.
struct Replay(VecDeque<Vec<u8>>);

impl Replay {
    fn new(draws: &Value) -> Self {
        Self(draws.as_array().unwrap().iter().map(hex).collect())
    }
}

impl RngCore for Replay {
    fn next_u32(&mut self) -> u32 {
        unimplemented!()
    }
    fn next_u64(&mut self) -> u64 {
        unimplemented!()
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        let d = self.0.pop_front().expect("no recorded draw left");
        assert_eq!(d.len(), dest.len(), "draw size");
        dest.copy_from_slice(&d);
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl CryptoRng for Replay {}

/// A store for a party whose keys are given by the vectors.
fn store(
    p: &Value,
    spk: Option<(&Value, &Value, &Value)>,
    opk: Option<(&Value, &Value)>,
) -> E2eeStore {
    let identity = pair(&p["ik_priv"]);
    assert_eq!(identity.public.to_bytes().to_vec(), hex(&p["ik_pub"]));
    let reg = u32::try_from(p["registration_id"].as_u64().unwrap()).unwrap();
    let spk_pair = spk.map_or_else(|| identity.clone(), |(_, k, _)| pair(k));
    let mut local = LocalIdentity::with_identity(&mut rand_core::OsRng, 2, &identity, 0);
    local.registration_id = reg;
    local.device_id = u32::try_from(p["device"].as_u64().unwrap()).unwrap();
    local.signed_prekey = SignedPreKey {
        id: spk.map_or(0, |(id, _, _)| u32::try_from(id.as_u64().unwrap()).unwrap()),
        pair: StoredKeyPair::from_pair(&spk_pair),
        signature: spk.map_or_else(Vec::new, |(_, _, s)| hex(s)),
        ts: 0,
    };
    local.prekeys = opk
        .map(|(id, k)| OneTimePreKey {
            id: u32::try_from(id.as_u64().unwrap()).unwrap(),
            pair: StoredKeyPair::from_pair(&pair(k)),
        })
        .into_iter()
        .collect();
    E2eeStore::with_identity(local)
}

fn addr(p: &Value) -> Address {
    Address::new(
        p["uid"].as_str().unwrap(),
        u32::try_from(p["device"].as_u64().unwrap()).unwrap(),
    )
}

#[test]
fn identity_from_uid_matches_zalo_pc() {
    let v = &vectors()["identity_from_uid"];
    let k = zalo_pc_identity(v["uid"].as_str().unwrap(), 2);
    assert_eq!(k.public.to_bytes().to_vec(), hex(&v["pub"]));
    assert_eq!(k.private.to_bytes().to_vec(), hex(&v["priv"]));
}

#[test]
fn zalo_signatures_verify_as_xeddsa() {
    let v = &vectors()["signature"];
    let public = PublicKey::from_bytes(&hex(&v["pub"])).unwrap();
    assert!(public.verify(&[&hex(&v["msg"])], &hex(&v["sig"])));
    assert!(!public.verify(&[b"other"], &hex(&v["sig"])));
}

#[test]
fn bundle_541_item_parses_and_verifies() {
    let v = vectors();
    let b = parse_bundle_item(&v["bundle_541"]).unwrap();
    assert_eq!(b.registration_id, 4321);
    assert_eq!(b.signed_prekey_id, 4322);
    assert_eq!(b.prekey.as_ref().unwrap().0, 4324);
    assert_eq!(b.identity_key.to_bytes().to_vec(), hex(&v["bob"]["ik_pub"]));
    assert!(b.verify());
}

/// The whole transcript: Alice (zalor) from Bob's bundle, both sides
/// replaying Zalo's draws; every encryption must equal Zalo's bytes, every
/// decryption must give the plaintext.
#[test]
fn transcript_matches_zalo_byte_for_byte() {
    let v = vectors();
    let (a, b) = (&v["alice"], &v["bob"]);
    let mut alice = store(a, None, None);
    let mut bob = store(
        b,
        Some((&b["spk_id"], &b["spk_priv"], &b["spk_sig"])),
        Some((&b["opk_id"], &b["opk_priv"])),
    );
    let mut alice_rng = Replay::new(&v["draws"]["alice"]);
    let mut bob_rng = Replay::new(&v["draws"]["bob"]);
    let bundle = parse_bundle_item(&v["bundle_541"]).unwrap();
    let (to_bob, to_alice) = (addr(b), addr(a));

    for (n, step) in v["transcript"].as_array().unwrap().iter().enumerate() {
        let who = step["who"].as_str().unwrap();
        let text = step["text"].as_str().unwrap_or_default();
        match step["op"].as_str().unwrap() {
            "process_bundle" => alice
                .build_session(&mut alice_rng, &to_bob, &bundle, 0)
                .unwrap(),
            "encrypt" => {
                let got = if who == "alice" {
                    alice.encrypt(&to_bob, text.as_bytes()).unwrap()
                } else {
                    bob.encrypt(&to_alice, text.as_bytes()).unwrap()
                };
                assert_eq!(
                    u64::from(got.kind),
                    step["type"].as_u64().unwrap(),
                    "step {n}"
                );
                let want = step["envelope"].as_str().unwrap();
                if got.kind == 3 {
                    // protobuf.js writes prekey fields in declaration order, prost in tag
                    // order: compare the fields, and the inner message byte for byte.
                    let g =
                        PreKeyMessage::parse(&Envelope::from_base64(&got.envelope).unwrap().body)
                            .unwrap();
                    let w =
                        PreKeyMessage::parse(&Envelope::from_base64(want).unwrap().body).unwrap();
                    assert_eq!(g, w, "step {n}");
                } else {
                    assert_eq!(got.envelope, want, "step {n}");
                }
            }
            "decrypt" => {
                let env = step["envelope"].as_str().unwrap();
                let plain = if who == "alice" {
                    alice.decrypt(&mut alice_rng, &to_bob, env, 0)
                } else {
                    bob.decrypt(&mut bob_rng, &to_alice, env, 0)
                }
                .unwrap_or_else(|e| panic!("step {n}: {e}"));
                assert_eq!(plain, text.as_bytes(), "step {n}");
            }
            other => panic!("unknown op {other}"),
        }
    }
    assert!(
        alice_rng.0.is_empty() && bob_rng.0.is_empty(),
        "every draw used"
    );
    // Bob used his one-time prekey.
    assert!(bob.local.as_ref().unwrap().prekeys.is_empty());
}

/// Replaying a message is a duplicate, as in libsignal (`MessageCounterError`).
#[test]
fn replayed_message_is_a_duplicate() {
    let v = vectors();
    let b = &v["bob"];
    let mut bob = store(
        b,
        Some((&b["spk_id"], &b["spk_priv"], &b["spk_sig"])),
        Some((&b["opk_id"], &b["opk_priv"])),
    );
    let mut rng = Replay::new(&v["draws"]["bob"]);
    let first = v["transcript"][1]["envelope"].as_str().unwrap();
    let to_alice = addr(&v["alice"]);
    assert_eq!(
        bob.decrypt(&mut rng, &to_alice, first, 0).unwrap(),
        b"hello 1"
    );
    assert_eq!(
        bob.decrypt(&mut rng, &to_alice, first, 0).unwrap_err(),
        Error::DuplicateMessage(0)
    );
}

#[test]
fn no_one_time_prekey_session() {
    let v = vectors();
    let c = &v["no_opk"];
    let b = &v["bob"];
    let mut bob = store(b, Some((&b["spk_id"], &b["spk_priv"], &b["spk_sig"])), None);
    let mut rng = Replay::new(&c["bob_draws"]);
    let plain = bob
        .decrypt(&mut rng, &addr(c), c["envelope"].as_str().unwrap(), 0)
        .unwrap();
    assert_eq!(plain, b"no opk");

    // And zalor's own initiator side gives Zalo's bytes.
    let mut carol = store(c, None, None);
    let mut crng = Replay::new(&c["draws"]);
    let mut bundle = parse_bundle_item(&v["bundle_541"]).unwrap();
    bundle.prekey = None;
    carol
        .build_session(&mut crng, &addr(b), &bundle, 0)
        .unwrap();
    let got = carol.encrypt(&addr(b), b"no opk").unwrap();
    let g = PreKeyMessage::parse(&Envelope::from_base64(&got.envelope).unwrap().body).unwrap();
    let w = PreKeyMessage::parse(
        &Envelope::from_base64(c["envelope"].as_str().unwrap())
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(g, w);
    assert_eq!(g.pre_key_id, None);
    WhisperMessage::parse(&g.message).unwrap();
}
