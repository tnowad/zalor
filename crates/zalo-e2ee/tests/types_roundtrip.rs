//! Every kind of encrypted send, built as the app builds it and read back by the other side:
//! between two clients in a 1-1 chat, and by both other members of a group of three. The
//! server's part is [`delivered`]: what it puts in the `content` of the message it delivers
//! (`docs/re/e2ee.md` §5.5-5.6).

use rand_core::OsRng;
use serde_json::{Value, json};
use zalo_e2ee::content;
use zalo_e2ee::media::{self, MediaKey};
use zalo_e2ee::outgoing::{
    self, Entry, FileFields, Forward, GifFields, LinkFields, PhotoFields, Tail,
};
use zalo_e2ee::protocol::E2eeExt;
use zalo_e2ee::{Address, E2eeStore, LocalIdentity, Result};

const ME: &str = "100";
const PEER: &str = "200";
const THIRD: &str = "300";
const GROUP: &str = "555";

type Build = Box<dyn Fn(&mut dyn FnMut(&[u8]) -> Result<String>, Tail<'_>) -> Result<Entry>>;

/// The message item the other side receives for `entry`.
fn delivered(kind: &str, entry: &Entry) -> Value {
    let e: Value = serde_json::from_str(&entry.to_json()).unwrap();
    let info = || serde_json::from_str::<Value>(e["msgInfo"].as_str().unwrap()).unwrap();
    let (msg_type, content) = match kind {
        "photo" => (
            "chat.photo",
            json!({"href": e.get("normalUrl").unwrap_or(&e["oriUrl"]), "thumb": e["thumbUrl"],
                   "params": e["prmE2EE"], "title": e["desc"]}),
        ),
        "file" => (
            "share.file",
            json!({"href": e["fileUrl"], "params": e["prmE2EE"], "title": e["fileName"]}),
        ),
        "link" => (
            "chat.recommended",
            json!({"action": "recommened.link", "href": e["href"], "params": e["prmE2EE"],
                   "title": e["title"], "thumb": e["thumb"], "description": e["desc"]}),
        ),
        "gif" => (
            "chat.gif",
            json!({"href": e["href"], "params": e["prmE2EE"], "thumb": e["thumb"]}),
        ),
        "contact" => {
            let i = info();
            (
                "chat.recommended",
                json!({"action": i["action"], "title": i["title"], "thumb": i["thumb"],
                       "description": i["desc"], "href": i["href"]}),
            )
        }
        "video" => {
            let i = info();
            (
                "chat.video.msg",
                json!({"href": i["videoUrl"], "thumb": i["thumbUrl"], "params": i["prmE2EE"],
                       "title": i["title"]}),
            )
        }
        "voice" => {
            let i = info();
            (
                "chat.voice",
                json!({"href": i["voiceUrl"], "params": i["prmE2EE"]}),
            )
        }
        "location" => {
            let i = info();
            (
                "chat.location.new",
                json!({"description": i["desc"], "title": i["title"], "params": i["prmE2EE"]}),
            )
        }
        other => panic!("{other}"),
    };
    json!({"msgType": msg_type, "content": content})
}

fn keyed(name: &str, plain: &[u8]) -> (String, Vec<u8>) {
    let (cipher, key) = media::encrypt(&mut OsRng, plain);
    (
        media::url_with_key(&format!("https://f.zdn.vn/{name}"), &key),
        cipher,
    )
}

/// Each kind with what its receiver must see, and the uploaded bytes of its media.
#[allow(clippy::type_complexity, clippy::too_many_lines)] // a table of cases
fn cases() -> Vec<(
    &'static str,
    Build,
    Vec<(&'static str, &'static str)>,
    Option<Vec<u8>>,
)> {
    let (photo, photo_body) = keyed("p.jpg", b"the picture");
    let (thumb, _) = keyed("t.jpg", b"small");
    let (file, file_body) = keyed("f.pdf", b"the file");
    let (video, video_body) = keyed("v.mp4", b"the video");
    let (voice, voice_body) = keyed("a.m4a", b"the recording");
    let photo = PhotoFields {
        photo_id: "1".into(),
        client_id: 1,
        desc: "chú thích".into(),
        width: 4,
        height: 3,
        raw_url: photo.clone(),
        thumb_url: thumb.clone(),
        normal_url: photo.clone(),
        hd_url: photo,
    };
    let file = FileFields {
        file_id: "2".into(),
        client_id: 2,
        file_name: "báo cáo.pdf".into(),
        file_url: file,
        size: 8,
        checksum: "c".into(),
    };
    let link = LinkFields {
        msg: "xem https://a.vn".into(),
        href: "https://a.vn".into(),
        src: "a.vn".into(),
        title: "Trang A".into(),
        desc: "mô tả".into(),
        thumb: "https://a.vn/t.jpg".into(),
        params: r#"{"type":1}"#.into(),
        kind: 1,
    };
    let gif = GifFields {
        href: "https://g.vn/o.gif".into(),
        thumb: "https://g.vn/n.gif".into(),
        width: 4,
        height: 3,
        source: 1,
    };
    let forward =
        |f: Forward| -> Build { Box::new(move |enc, tail| outgoing::forward(enc, &f, tail)) };
    vec![
        (
            "photo",
            Box::new(move |enc, tail| outgoing::photo(enc, &photo, tail)),
            vec![("title", "chú thích")],
            Some(photo_body),
        ),
        (
            "file",
            Box::new(move |enc, tail| outgoing::file(enc, &file, tail)),
            vec![("title", "báo cáo.pdf")],
            Some(file_body),
        ),
        (
            "link",
            Box::new(move |enc, tail| outgoing::link(enc, &link, tail)),
            vec![
                ("href", "https://a.vn"),
                ("title", "Trang A"),
                ("description", "mô tả"),
            ],
            None,
        ),
        (
            "gif",
            Box::new(move |enc, tail| outgoing::gif(enc, &gif, tail)),
            vec![
                ("href", "https://g.vn/o.gif"),
                ("thumb", "https://g.vn/n.gif"),
            ],
            None,
        ),
        (
            "contact",
            forward(Forward::Contact {
                title: "An".into(),
                thumb: "https://a.vn/av.jpg".into(),
                info: r#"{"gUid":"g9"}"#.into(),
                href: "https://zalo.me/qr".into(),
            }),
            vec![("title", "An"), ("description", r#"{"gUid":"g9"}"#)],
            None,
        ),
        (
            "video",
            forward(Forward::Video {
                title: String::new(),
                video_url: video,
                thumb_url: thumb,
                width: 4,
                height: 3,
                duration_ms: 1000,
                size: 9,
            }),
            vec![],
            Some(video_body),
        ),
        (
            "voice",
            forward(Forward::Voice { voice_url: voice }),
            vec![("params", "{}")],
            Some(voice_body),
        ),
        (
            "location",
            forward(Forward::Location {
                desc: "Số 1".into(),
                title: "Nhà".into(),
                lat: 21.5,
                lon: 105.25,
            }),
            vec![("title", "Nhà"), ("description", "Số 1")],
            None,
        ),
    ]
}

fn check(msg: &Value, want: &[(&str, &str)], body: Option<&[u8]>) {
    for (k, v) in want {
        assert_eq!(msg["content"][*k], *v, "{msg}");
    }
    if let Some(body) = body {
        let href = msg["content"]["href"].as_str().unwrap();
        let (key, _) = MediaKey::from_url(href).unwrap().unwrap();
        assert!(media::decrypt(&key, body).is_ok());
    }
}

#[test]
fn every_kind_reaches_the_other_side_of_a_one_to_one_chat() {
    let mut pc = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 2, 0));
    let mut phone = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let to = Address::new(PEER, 0);
    let from = Address::new(ME, 2);
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    pc.build_session(&mut OsRng, &to, &bundle, 1).unwrap();
    for (kind, build, want, body) in cases() {
        let ext = E2eeExt::default();
        let tail = Tail::Device {
            ext: &ext,
            to: PEER,
            device: 0,
        };
        let mut plain_fields = Vec::new();
        let mut enc = |p: &[u8]| {
            plain_fields.push(String::from_utf8_lossy(p).into_owned());
            pc.encrypt(&to, p).map(|e| e.envelope)
        };
        let entry = build(&mut enc, tail).unwrap();
        let wire = entry.to_json();
        for secret in plain_fields.iter().filter(|s| s.len() > 4) {
            assert!(!wire.contains(secret.as_str()), "{kind}: {secret}");
        }
        let mut msg = delivered(kind, &entry);
        content::decrypt_message(&mut msg, |c| phone.decrypt(&mut OsRng, &from, c, 2)).unwrap();
        check(&msg, &want, body.as_deref());
    }
}

#[test]
fn every_kind_reaches_both_other_members_of_a_group_of_three() {
    let mut pc = E2eeStore::default();
    let mut second = E2eeStore::default();
    let mut third = E2eeStore::default();
    let dist = pc.own_distribution(&mut OsRng, GROUP, ME, 2);
    second.process_distribution(GROUP, ME, 2, &dist).unwrap();
    third.process_distribution(GROUP, ME, 2, &dist).unwrap();
    // Each member sends too: the others hold their key.
    let theirs = second.own_distribution(&mut OsRng, GROUP, PEER, 0);
    pc.process_distribution(GROUP, PEER, 0, &theirs).unwrap();
    third.process_distribution(GROUP, PEER, 0, &theirs).unwrap();
    let thirds = third.own_distribution(&mut OsRng, GROUP, THIRD, 1);
    pc.process_distribution(GROUP, THIRD, 1, &thirds).unwrap();
    second
        .process_distribution(GROUP, THIRD, 1, &thirds)
        .unwrap();

    let tail = || Tail::Group {
        grid: GROUP,
        client_id: 7,
    };
    for (kind, build, want, body) in cases() {
        let mut enc = |p: &[u8]| pc.group_encrypt(&mut OsRng, GROUP, ME, 2, p);
        let entry = build(&mut enc, tail()).unwrap();
        assert!(entry.get("toId").is_none(), "{kind}");
        assert_eq!(entry.get("grid"), Some(&Value::from(GROUP)), "{kind}");
        for reader in [&mut second, &mut third] {
            let mut msg = delivered(kind, &entry);
            content::decrypt_message(&mut msg, |c| reader.group_decrypt(GROUP, ME, 2, c)).unwrap();
            check(&msg, &want, body.as_deref());
        }
        // And from a member to the two others.
        let mut enc = |p: &[u8]| second.group_encrypt(&mut OsRng, GROUP, PEER, 0, p);
        let entry = build(&mut enc, tail()).unwrap();
        for reader in [&mut pc, &mut third] {
            let mut msg = delivered(kind, &entry);
            content::decrypt_message(&mut msg, |c| reader.group_decrypt(GROUP, PEER, 0, c))
                .unwrap();
            check(&msg, &want, body.as_deref());
        }
    }
}
