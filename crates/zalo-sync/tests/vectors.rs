//! Known-answer tests against vectors produced by Zalo's own wasm
//! (`libzproto_wasm_bg.5ea0fb2c…` and `trusted_device_protocol_bg.97af2bf5…`),
//! run in Node from the local Zalo install. Only the resulting bytes are
//! committed; no Zalo code is.

use rand_core::OsRng;
use serde_json::Value;
use zalo_sync::Error;
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey};
use zalo_sync::proto::DeviceListProto;
use zalo_sync::sync::{self, SessionRecord};
use zalo_sync::trust::{self, DeviceType, LinkingQr};

fn vectors() -> Value {
    serde_json::from_str(include_str!("vectors.json")).expect("valid JSON")
}

fn hex(v: &Value) -> Vec<u8> {
    let s = v.as_str().expect("hex string");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex digit"))
        .collect()
}

fn items<'a>(v: &'a Value, key: &str) -> &'a Vec<Value> {
    let list = v[key].as_array().expect("array");
    assert!(!list.is_empty(), "no {key} vectors");
    list
}

fn public(v: &Value) -> PublicKey {
    PublicKey::from_bytes(&hex(v)).expect("public key")
}

fn private(v: &Value) -> PrivateKey {
    PrivateKey::from_bytes(&hex(v)).expect("private key")
}

#[test]
fn key_derivation_and_agreement() {
    for v in items(&vectors(), "keys") {
        let key = private(&v["private"]);
        assert_eq!(
            key.to_bytes().to_vec(),
            hex(&v["private"]),
            "wasm keys are stored clamped"
        );
        assert_eq!(key.public_key().to_bytes().to_vec(), hex(&v["public"]));
        assert_eq!(
            key.agree(&public(&v["peer_public"])).to_vec(),
            hex(&v["agreement"])
        );
    }
}

#[test]
fn wasm_signatures_verify() {
    for v in items(&vectors(), "signatures") {
        let key = public(&v["public"]);
        let msg = hex(&v["message"]);
        let sig = hex(&v["signature"]);
        assert!(key.verify(&[&msg], &sig));
        let mut bad = msg.clone();
        bad.push(0);
        assert!(!key.verify(&[&bad], &sig));
    }
}

#[test]
fn metadata_vectors_decrypt() {
    for v in items(&vectors(), "metadata") {
        let identity = KeyPair::from_private(private(&v["receiver_identity_private"]));
        assert_eq!(identity.public, public(&v["receiver_identity_public"]));
        let ephemeral = private(&v["receiver_ephemeral_private"]);
        let dec = sync::decrypt_metadata(&hex(&v["ciphertext"]), &identity, &ephemeral).unwrap();
        assert_eq!(dec.plaintext, hex(&v["plaintext"]));
        assert_eq!(dec.sender_identity, public(&v["sender_public"]));
        assert_eq!(dec.session.to_bytes(), hex(&v["session_record"]));
        assert_eq!(
            dec.session.session_id_base64(),
            v["session_id_base64"].as_str().unwrap()
        );

        let sid = sync::session_id(
            &dec.sender_identity,
            &identity.public,
            &public(&v["receiver_ephemeral_public"]),
        );
        assert_eq!(dec.session.session_id, sid.to_vec());
        assert_eq!(
            dec.session.session_id_base64(),
            v["get_session_id"].as_str().unwrap()
        );
    }
}

#[test]
fn message_vectors_decrypt() {
    for v in items(&vectors(), "messages") {
        let session = SessionRecord::from_bytes(&hex(&v["session_record"])).unwrap();
        assert_eq!(
            session.session_id_base64(),
            v["session_id_base64"].as_str().unwrap()
        );
        let ct = hex(&v["ciphertext"]);
        assert_eq!(
            sync::decrypt_message(&session, &ct).unwrap(),
            hex(&v["plaintext"])
        );
        let mut bad = ct.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(
            sync::decrypt_message(&session, &bad).unwrap_err(),
            Error::Decryption
        );
    }
}

#[test]
fn messages_we_encrypt_use_the_wasm_session() {
    let all = vectors();
    let v = &items(&all, "messages")[0];
    let session = SessionRecord::from_bytes(&hex(&v["session_record"])).unwrap();
    let ct = sync::encrypt_message(&mut OsRng, &session, b"round trip");
    assert_eq!(sync::decrypt_message(&session, &ct).unwrap(), b"round trip");
}

#[test]
fn qr_vectors_encode_exactly() {
    for v in items(&vectors(), "qr") {
        let qr = LinkingQr {
            token: v["token"].as_str().unwrap().to_owned(),
            identity_key: public(&v["identity_key"]),
            linking_secret: v["linking_secret"]
                .as_str()
                .map(|_| hex(&v["linking_secret"]).try_into().unwrap()),
            timestamp: v["timestamp"].as_u64().unwrap(),
            device_type: DeviceType::from_wire(
                i32::try_from(v["device_type"].as_i64().unwrap()).unwrap(),
            )
            .unwrap(),
            relink_id: v["relink_id"].as_str().map(|_| hex(&v["relink_id"])),
        };
        let text = v["qr"].as_str().unwrap();
        assert_eq!(qr.to_qr_string(), text);
        assert_eq!(LinkingQr::parse(text).unwrap(), qr);
    }
}

#[test]
fn relink_id_vector() {
    for v in items(&vectors(), "relink") {
        let id = trust::relink_id(
            &hex(&v["linking_secret"]),
            v["linking_timestamp"].as_u64().unwrap(),
            &public(&v["companion"]),
            &public(&v["primary"]),
        );
        assert_eq!(id.to_vec(), hex(&v["relink_id"]));
    }
}

#[test]
fn linking_proof_vector() {
    for v in items(&vectors(), "linking") {
        let companion = KeyPair::from_private(private(&v["companion_private"]));
        let secret = hex(&v["linking_secret"]);
        let data = hex(&v["enc_link_data"]);
        let mac = hex(&v["enc_link_hmac"]);
        let primary = public(&v["primary_public"]);
        assert_eq!(trust::linking_mac(&secret, &data, &primary).to_vec(), mac);

        let proof = trust::create_companion_linking_proof(
            &mut OsRng,
            &companion,
            &secret,
            &data,
            &mac,
            DeviceType::from_wire(i32::try_from(v["device_type"].as_i64().unwrap()).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(proof.link_id.to_string(), v["link_id"].as_str().unwrap());
        assert_eq!(proof.master_id, v["master_id"].as_str().unwrap());
        assert_eq!(
            u64::from(proof.companion_id),
            v["companion_id"].as_u64().unwrap()
        );
        assert_eq!(
            proof.linking_timestamp.to_string(),
            v["linking_timestamp"].as_str().unwrap()
        );
        assert_eq!(proof.primary_identity, primary);
        assert_eq!(proof.linking_metadata, hex(&v["linking_metadata"]));
        assert_eq!(proof.account_signature, hex(&v["account_signature"]));

        // Zalo's device signature and ours both cover the same input.
        let mut msg = b"D2".to_vec();
        msg.extend_from_slice(&proof.linking_metadata);
        msg.extend_from_slice(&companion.public.to_bytes());
        msg.extend_from_slice(&primary.to_bytes());
        assert!(
            companion
                .public
                .verify(&[&msg], &hex(&v["device_signature"]))
        );
        assert!(companion.public.verify(&[&msg], &proof.device_signature));

        let mut bad = mac.clone();
        bad[0] ^= 1;
        assert_eq!(
            trust::create_companion_linking_proof(
                &mut OsRng,
                &companion,
                &secret,
                &data,
                &bad,
                DeviceType::Pc
            )
            .unwrap_err(),
            Error::InvalidLinkingMac
        );
    }
}

#[test]
fn device_list_vectors() {
    use prost::Message as _;
    for v in items(&vectors(), "device_lists") {
        let bytes = hex(&v["bytes"]);
        let primary = public(&v["primary_public"]);
        let result = trust::verify_device_list(&bytes, &primary);
        match v["expect"].as_str().unwrap() {
            "ok" => {
                assert!(v["wasm_is_trusted"].as_bool().unwrap());
                let list = result.unwrap();
                assert_eq!(
                    list.companions.len(),
                    DeviceListProto::decode(bytes.as_slice())
                        .unwrap()
                        .companion_list
                        .len()
                );
            }
            "list_signature" => {
                assert!(!v["wasm_is_trusted"].as_bool().unwrap());
                assert_eq!(result.unwrap_err(), Error::InvalidSignature("device list"));
            }
            other => panic!("unknown expectation {other}"),
        }
    }
}
