#![allow(clippy::many_single_char_names)]

//! A photo, a file, a sticker and a reply sent from this computer to a simulated phone, and a
//! group conversation between three devices, through the same entry builders and field
//! decryption the app uses: what the phone gets after the server copies each device's entry
//! into the message it delivers (`desc` → `title`, `prmE2EE` → `params`, URLs → `href` /
//! `thumb`, as `docs/re/e2ee.md` §5.3–5.4 describe).

use rand_core::OsRng;
use serde_json::{Value, json};
use zalo_e2ee::content::{self, number_bytes};
use zalo_e2ee::media::{self, MediaKey};
use zalo_e2ee::outgoing::{self, FileFields, PhotoFields, QuoteFields, Tail};
use zalo_e2ee::protocol::E2eeExt;
use zalo_e2ee::{Address, E2eeStore, LocalIdentity};

const ME: &str = "100";
const PEER: &str = "200";

/// This computer (device 2) with a session to the peer's phone (device 0).
fn pair() -> (E2eeStore, E2eeStore) {
    let mut pc = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 2, 0));
    let phone = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    pc.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    (pc, phone)
}

fn entry_json(e: &outgoing::Entry) -> Value {
    serde_json::from_str(&e.to_json()).unwrap()
}

#[test]
fn photo_reaches_the_phone_and_downloads() {
    let (mut pc, mut phone) = pair();
    let picture = b"\xff\xd8\xff jpeg bytes".to_vec();
    // Encrypted before upload; the server stores `uploaded` and answers a URL.
    let (uploaded, key) = media::encrypt(&mut OsRng, &picture);
    let url = media::url_with_key("https://photo.talk.zdn.vn/a/b.jpg", &key);
    let fields = PhotoFields {
        photo_id: "9".into(),
        client_id: 1,
        width: 4,
        height: 3,
        raw_url: url.clone(),
        thumb_url: url.clone(),
        normal_url: url.clone(),
        hd_url: url,
        ..PhotoFields::default()
    };
    let to = Address::new(PEER, 0);
    let mut enc = |p: &[u8]| pc.encrypt(&to, p).map(|e| e.envelope);
    let e = entry_json(
        &outgoing::photo(
            &mut enc,
            &fields,
            Tail::Device {
                ext: &E2eeExt::default(),
                to: PEER,
                device: 0,
            },
        )
        .unwrap(),
    );
    // The server keeps the key ciphertext in the URL; nothing in the entry is the key.
    assert!(!e.to_string().contains(&key.to_base64()));
    // What the phone receives.
    let mut msg = json!({"msgType": "chat.photo", "content": {
        "href": e["normalUrl"], "thumb": e["thumbUrl"], "params": e["prmE2EE"],
        "title": e["desc"], "description": ""}});
    let from = Address::new(ME, 2);
    content::decrypt_message(&mut msg, |c| phone.decrypt(&mut OsRng, &from, c, 2)).unwrap();
    let href = msg["content"]["href"].as_str().unwrap();
    let (k, bare) = MediaKey::from_url(href).unwrap().unwrap();
    assert_eq!(bare, "https://photo.talk.zdn.vn/a/b.jpg");
    assert_eq!(media::decrypt(&k, &uploaded).unwrap(), picture);
    let params: Value = serde_json::from_str(msg["content"]["params"].as_str().unwrap()).unwrap();
    assert_eq!(
        (params["width"].as_u64(), params["height"].as_u64()),
        (Some(4), Some(3))
    );
}

#[test]
fn file_sticker_and_reply_reach_the_phone() {
    let (mut pc, mut phone) = pair();
    let to = Address::new(PEER, 0);
    let from = Address::new(ME, 2);
    let doc = b"%PDF-1.7 report".to_vec();
    let (uploaded, key) = media::encrypt(&mut OsRng, &doc);
    let fields = FileFields {
        file_id: "5".into(),
        client_id: 2,
        file_name: "báo cáo.pdf".into(),
        file_url: media::url_with_key("https://f.zdn.vn/x", &key),
        size: doc.len() as u64,
        checksum: "abc".into(),
    };
    let ext = E2eeExt::default();
    let f = {
        let mut enc = |p: &[u8]| pc.encrypt(&to, p).map(|e| e.envelope);
        entry_json(
            &outgoing::file(
                &mut enc,
                &fields,
                Tail::Device {
                    ext: &ext,
                    to: PEER,
                    device: 0,
                },
            )
            .unwrap(),
        )
    };
    let mut msg = json!({"msgType": "share.file", "content": {
        "href": f["fileUrl"], "params": f["prmE2EE"], "title": f["fileName"], "thumb": f["thumb"]}});
    content::decrypt_message(&mut msg, |c| phone.decrypt(&mut OsRng, &from, c, 3)).unwrap();
    assert_eq!(msg["content"]["title"], "báo cáo.pdf");
    let (k, _) = MediaKey::from_url(msg["content"]["href"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(media::decrypt(&k, &uploaded).unwrap(), doc);

    let s = {
        let mut enc = |p: &[u8]| pc.encrypt(&to, p).map(|e| e.envelope);
        let mut e = outgoing::sticker(&mut enc, 46_990, 10_420, 7, 3).unwrap();
        e.device_tail(&ext, PEER, 0);
        entry_json(&e)
    };
    let mut msg = json!({"msgType": "chat.sticker", "content": {
        "id": s["stickerId"], "catId": s["cateId"], "type": s["type"]}});
    content::decrypt_message(&mut msg, |c| phone.decrypt(&mut OsRng, &from, c, 4)).unwrap();
    assert_eq!(
        msg["content"],
        json!({"id": 46_990, "catId": 10_420, "type": 7})
    );
    assert_eq!(number_bytes(46_990), [0x8e, 0xb7, 0, 0]);

    let q = QuoteFields {
        msg: "câu gốc".into(),
        owner_name: "An".into(),
        owner_global_id: "g-200".into(),
        msg_id: "77".into(),
        cli_msg_id: "78".into(),
        msg_type: 1,
        ts: 5,
        ..QuoteFields::default()
    };
    let r = {
        let mut enc = |p: &[u8]| pc.encrypt(&to, p).map(|e| e.envelope);
        entry_json(&outgoing::quote(&mut enc, "trả lời", None, &q, &ext, PEER, 0).unwrap())
    };
    let mut msg = json!({"msgType": "webchat", "content": r["message"], "quote": {
        "msg": r["qmsg"], "fromD": r["qmsgOwnerDName"], "gOwnerId": r["qmsgOwner"],
        "globalMsgId": 77, "cliMsgId": 78}});
    let out =
        content::decrypt_message(&mut msg, |c| phone.decrypt(&mut OsRng, &from, c, 5)).unwrap();
    assert_eq!(msg["content"], "trả lời");
    assert_eq!(msg["quote"]["msg"], "câu gốc");
    assert_eq!(msg["quote"]["fromD"], "An");
    assert_eq!(out.global_ids, vec!["g-200"]);
}

#[test]
fn group_members_read_each_other() {
    // Three devices: this computer, a member's phone, our own phone.
    let mut pc = E2eeStore::default();
    let mut member = E2eeStore::default();
    let mut own_phone = E2eeStore::default();
    let g = "555";
    let dist = pc.own_distribution(&mut OsRng, g, ME, 2);
    member.process_distribution(g, ME, 2, &dist).unwrap();
    own_phone.process_distribution(g, ME, 2, &dist).unwrap();
    let mut enc = |p: &[u8]| pc.group_encrypt(&mut OsRng, g, ME, 2, p);
    let e = entry_json(&outgoing::group_text(&mut enc, "chào nhóm", None, g, 1).unwrap());
    for reader in [&mut member, &mut own_phone] {
        let mut msg = json!({"msgType": "webchat", "content": e["message"]});
        content::decrypt_message(&mut msg, |c| reader.group_decrypt(g, ME, 2, c)).unwrap();
        assert_eq!(msg["content"], "chào nhóm");
    }
    // The member answers with their key; we read their message.
    let theirs = member.own_distribution(&mut OsRng, g, PEER, 0);
    pc.process_distribution(g, PEER, 0, &theirs).unwrap();
    let env = member
        .group_encrypt(&mut OsRng, g, PEER, 0, "ok".as_bytes())
        .unwrap();
    assert_eq!(pc.group_decrypt(g, PEER, 0, &env).unwrap(), b"ok");
    // The member leaves: we drop their key and re-key; the old key no longer covers new
    // messages.
    pc.remove_group_member(g, PEER);
    pc.reset_own_sender_key(g, ME, 2);
    assert!(pc.group_decrypt(g, PEER, 0, &env).is_err());
    let after = pc
        .group_encrypt(&mut OsRng, g, ME, 2, "sau khi rời".as_bytes())
        .unwrap();
    assert!(member.group_decrypt(g, ME, 2, &after).is_err());
}
