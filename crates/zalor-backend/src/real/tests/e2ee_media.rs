//! Every kind of message in encrypted chats, through the backend against the fake server: what
//! zalor sends is read by the other side's `zalo-e2ee` store (in a 1-1 chat, and by both other
//! members of a group of three), media bytes included, and what a member sends is shown.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rand_core::OsRng;
use zalo_client::api::e2ee::EncryptUserIds;
use zalo_client::api::{GetGroupInfo, GetProfilesV2};
use zalo_e2ee::media::{self, MediaKey};
use zalo_e2ee::outgoing::{self, Forward, GifFields, Tail};
use zalo_e2ee::{Address, E2eeStore, LocalIdentity};
use zalor_model::{AttachCommand, LocalId, MediaSource, MessageBody, OutgoingItem};

use super::e2ee::{PEER, answer, bundle_item, devices, ready, session_push};
use super::*;

const SECOND: &str = "u2";
const THIRD: &str = "u4";

/// The other side's devices, by uid.
pub(super) struct Others {
    pub(super) stores: Vec<(&'static str, E2eeStore)>,
    /// How many uploads the fake server has named the URLs of.
    pub(super) named: usize,
    /// Every websocket payload the app sent.
    pub(super) frames: Vec<Vec<u8>>,
}

impl Others {
    pub(super) fn get(&mut self, uid: &str) -> &mut E2eeStore {
        &mut self.stores.iter_mut().find(|(u, _)| *u == uid).unwrap().1
    }
}

/// The upload endpoints: ids count up.
pub(super) fn uploads(h: &Harness) {
    let next = Arc::new(AtomicU64::new(1));
    for domain in ["message", "group"] {
        for (path, photo) in [
            ("photo_original/upload", true),
            ("video/thumb/upload", true),
            ("asyncfile/upload", false),
            ("video/file/upload", false),
        ] {
            let next = next.clone();
            let url = format!("{}/api/{domain}/{path}", host(DomainType::File));
            h.http.route(&url, move |_| {
                let id = next.fetch_add(1, Ordering::SeqCst).to_string();
                let data = if photo {
                    json!({"finished": 1, "photoId": id})
                } else {
                    json!({"finished": 1, "fileId": id})
                };
                Ok(reply(ok(&data)))
            });
        }
    }
}

/// Pushes the control of every upload made since the last call: `https://f.zdn.vn/<id>`.
pub(super) fn name_uploads(h: &Harness, conn: &mut ServerConn, named: &mut usize) {
    let made: Vec<bool> = h
        .http
        .requests()
        .iter()
        .filter(|r| r.url.path().ends_with("/upload"))
        .map(|r| {
            let path = r.url.path();
            path.ends_with("/photo_original/upload") || path.ends_with("/thumb/upload")
        })
        .collect();
    for n in *named + 1..=made.len() {
        let link = format!("https://f.zdn.vn/{n}");
        let id = n.to_string();
        let content = if made[n - 1] {
            json!({"act_type": "photo_success", "act": "photo", "fileId": id,
                   "data": {"org": link, "hd": link, "thumb": link}})
        } else {
            json!({"act_type": "file_done", "fileId": id, "data": {"url": link}})
        };
        conn.push(
            601,
            0,
            &json!({"lastActionId": id, "controls":
                [{"actionId": id, "controlId": id, "content": content}]}),
        );
    }
    *named = made.len();
}

/// The bytes uploaded as the file the fake server calls `url`, decrypted with its key.
pub(super) fn uploaded(h: &Harness, url: &str) -> Vec<u8> {
    let (key, bare) = MediaKey::from_url(url).expect("a keyed url").unwrap();
    let id: usize = bare.rsplit('/').next().unwrap().parse().unwrap();
    let chunks: Vec<Vec<u8>> = h
        .http
        .requests()
        .iter()
        .filter(|r| r.url.path().ends_with("/upload"))
        .map(|r| r.multipart.as_ref().unwrap().parts[0].data.to_vec())
        .collect();
    // Every upload here is one chunk.
    media::decrypt(&key, &chunks[id - 1]).unwrap()
}

/// Answers key requests (541) and sender keys (561) until `url` was posted to.
pub(super) fn serve_until(
    h: &Harness,
    conn: &mut ServerConn,
    others: &mut Others,
    url: &str,
    before: usize,
) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        name_uploads(h, conn, &mut others.named);
        if let Some(r) = h.http.requests_to(url).get(before) {
            return params(r);
        }
        assert!(
            Instant::now() < deadline,
            "no request to {url}: {:?}; {:?}",
            h.events
                .try_iter()
                .filter_map(|e| match e {
                    ClientEvent::Forwarded { failed, .. } => Some(format!("{failed:?}")),
                    ClientEvent::SendFailed { reason, .. } => Some(reason),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            h.http
                .requests()
                .iter()
                .map(|r| r.url.path().to_owned())
                .collect::<Vec<_>>()
        );
        let frame = h.rt.block_on(async {
            tokio::time::timeout(Duration::from_millis(50), conn.next_frame()).await
        });
        let Ok(Some(f)) = frame else {
            continue;
        };
        others.frames.push(f.payload.clone());
        let v: Value = serde_json::from_slice(&f.payload).unwrap_or_default();
        let data = match f.cmd {
            541 => {
                let asked = v["data"].to_string();
                let keys: Vec<Value> = others
                    .stores
                    .iter()
                    .filter(|(uid, _)| asked.contains(uid))
                    .map(|(uid, s)| json!({"uid": uid, "err": 0, "keys": [bundle_item(s)]}))
                    .collect();
                json!({"err": 0, "keys": keys})
            }
            561 => {
                let d = &v["data"];
                let uid = d["uidTo"].as_str().unwrap_or_default();
                let env = d["data"][0]["data"].as_str().unwrap();
                let store = others.get(uid);
                let dist = store
                    .decrypt(&mut OsRng, &Address::new(UID, 2), env, 1)
                    .unwrap();
                store.process_distribution("g1", UID, 2, &dist).unwrap();
                json!({"err": 0})
            }
            _ => continue,
        };
        assert!(conn.push(f.cmd, 0, &json!({"reqId": v["reqId"], "data": data})));
    }
}

fn source(name: &str, bytes: &[u8]) -> Vec<OutgoingItem> {
    // A new id each time, as the model gives: the queue keeps its copy of a file by it, and
    // removes that after the send ends, whatever has taken the id since.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    vec![OutgoingItem {
        local_id: LocalId(1_800_000_100_000 + n),
        source: MediaSource::Bytes {
            name: name.into(),
            data: bytes.to_vec().into(),
        },
        size: bytes.len() as u64,
    }]
}

/// A small PNG with a side over the thumbnail's.
fn picture() -> Vec<u8> {
    let img = image::RgbImage::from_fn(500, 20, |x, y| image::Rgb([x as u8, y as u8, 7]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Sends one of every kind to `conv` and checks what each reader makes of it. `entry` turns
/// the request's params into one reader's fields.
#[allow(clippy::too_many_lines, clippy::similar_names)] // one exchange per kind
fn send_all(
    h: &mut Harness,
    conn: &mut ServerConn,
    others: &mut Others,
    conv: &ConvId,
    group: bool,
) {
    let base = if group {
        format!("{}/api/e2ee/pc/group", host(DomainType::ChatE2eeGroup))
    } else {
        format!("{}/api/e2ee/pc/message", host(DomainType::ChatE2ee))
    };
    let readers: Vec<&'static str> = if group {
        vec![SECOND, THIRD]
    } else {
        vec![PEER]
    };
    // The contact card's lookups.
    h.http.route("https://friend.test/api/friend/mget-qr", |_| {
        Ok(reply(ok(
            &json!({(SECOND): "https://qr.example/SECRET-QR"}),
        )))
    });
    h.http.route(&super::url::<EncryptUserIds>(), |_| {
        Ok(reply(ok(&json!({(SECOND): "global-u2"}))))
    });
    h.http.route(&super::url::<GetProfilesV2>(), |_| {
        Ok(reply(ok(&json!({"changed_profiles": {(SECOND):
            {"userId": SECOND, "displayName": "SecretPerson",
             "avatar": "https://a/secret-avatar.jpg"}}}))))
    });
    let picture = picture();
    let voice = b"SECRET-VOICE, not really aac".to_vec();
    let document = b"%PDF SECRET-CONTENT".to_vec();
    let clip =
        zalor_video::testing::TempClip::new(&zalor_video::testing::sample_clip(10, 10, 5, false));
    let video = std::fs::read(clip.path()).unwrap();
    let named = tempfile::tempdir().unwrap();
    let video_path = named.path().join("secret-video-name.mp4");
    std::fs::write(&video_path, &video).unwrap();
    let sends: Vec<(&str, Command)> = vec![
        (
            "photo",
            Command::Attach(AttachCommand::SendPhotos {
                conv: conv.clone(),
                items: source("secret-photo-name.png", &picture),
                hd: false,
            }),
        ),
        (
            "file",
            Command::Attach(AttachCommand::SendFiles {
                conv: conv.clone(),
                items: source("secret-file-name.pdf", &document),
            }),
        ),
        (
            "forward",
            Command::Attach(AttachCommand::SendVoice {
                conv: conv.clone(),
                item: source("secret-voice-name.aac", &voice).remove(0),
                duration_ms: 1000,
            }),
        ),
        (
            "gif",
            Command::Gif(zalor_model::GifCommand::Send {
                conv: conv.clone(),
                local_id: LocalId(1_800_000_000_901),
                gif: zalor_model::GifItem {
                    id: "g".into(),
                    preview_url: "https://g/p.jpg".into(),
                    normal_url: "https://g/secret-n.gif".into(),
                    original_url: "https://g/secret-o.gif".into(),
                    width: 10,
                    height: 10,
                },
            }),
        ),
        (
            "link",
            Command::Link(zalor_model::link_preview::LinkCommand::Send {
                conv: conv.clone(),
                local_id: LocalId(1_800_000_000_902),
                text: Box::new(zalor_model::RichText::plain("see https://secret-link.vn")),
                link: Box::new(zalor_model::link_preview::OutLink {
                    href: "https://secret-link.vn".into(),
                    title: "SecretTitle".into(),
                    desc: String::new(),
                    thumb: String::new(),
                    src: "a.vn".into(),
                    media: "{}".into(),
                    kind: 0,
                }),
            }),
        ),
        (
            "forward",
            Command::Attach(AttachCommand::SendVideos {
                conv: conv.clone(),
                items: vec![OutgoingItem {
                    local_id: LocalId(1_800_000_000_903),
                    source: MediaSource::Path(video_path.clone()),
                    size: video.len() as u64,
                }],
                cover_ms: 0,
            }),
        ),
        (
            "forward",
            Command::Attach(AttachCommand::SendContactCard {
                conv: conv.clone(),
                local_id: LocalId(1_800_000_000_904),
                contact: zalor_model::UserId::new(SECOND),
            }),
        ),
    ];
    for (n, (endpoint, command)) in sends.into_iter().enumerate() {
        let url = format!("{base}/{endpoint}");
        if group {
            h.http.push_ok(
                &super::url::<GetGroupInfo>(),
                200,
                &ok(
                    &json!({"gridInfoMap": {"g1": {"groupId": "g1", "memVerList":
                    [format!("{UID}_0"), format!("{SECOND}_0"), format!("{THIRD}_0")]}}}),
                ),
            );
        }
        let before = h.http.requests_to(&url).len();
        h.http
            .push_ok(&url, 200, &ok(&json!({"msgId": format!("{}", 900 + n)})));
        h.send(command);
        let p = serve_until(h, conn, others, &url, before);
        let entry: Value = if group {
            p
        } else {
            let list: Value = serde_json::from_str(p["listParams"].as_str().unwrap()).unwrap();
            list[0].clone()
        };
        for reader in &readers {
            let store = others.get(reader);
            let mut read = |v: &Value| -> String {
                let c = v.as_str().unwrap();
                let plain = if group {
                    store.group_decrypt("g1", UID, 2, c)
                } else {
                    store.decrypt(&mut OsRng, &Address::new(UID, 2), c, 2)
                };
                String::from_utf8(plain.unwrap()).unwrap()
            };
            // A media URL carries its key encrypted.
            let mut keyed = |url: &Value| -> String {
                let url = url.as_str().unwrap();
                let key = read(&json!(media::key_param(url).unwrap()));
                media::with_key_param(url, &key)
            };
            match n {
                0 => {
                    let full = entry.get("normalUrl").filter(|v| *v != "");
                    let full = keyed(full.unwrap_or(&entry["oriUrl"]));
                    let thumb = keyed(&entry["thumbUrl"]);
                    assert_ne!(full, thumb, "its own thumbnail");
                    assert!(uploaded(h, &thumb).len() < 200 * 1024);
                    assert_eq!(&uploaded(h, &full)[..3], [0xff, 0xd8, 0xff]);
                }
                1 => {
                    assert_eq!(uploaded(h, &keyed(&entry["fileUrl"])), document);
                    assert_eq!(read(&entry["fileName"]), "secret-file-name.pdf");
                }
                2 => {
                    let info: Value =
                        serde_json::from_str(entry["msgInfo"].as_str().unwrap()).unwrap();
                    let url = info["voiceUrl"].as_str().unwrap();
                    let key = read(&json!(media::key_param(url).unwrap()));
                    assert_eq!(uploaded(h, &media::with_key_param(url, &key)), voice);
                }
                3 => assert_eq!(read(&entry["href"]), "https://g/secret-o.gif"),
                4 => assert_eq!(read(&entry["href"]), "https://secret-link.vn"),
                _ => {
                    let info: Value =
                        serde_json::from_str(entry["msgInfo"].as_str().unwrap()).unwrap();
                    if n == 6 {
                        assert_eq!(read(&info["title"]), "SecretPerson");
                        assert!(read(&info["desc"]).contains("global-u2"));
                    } else {
                        let url = info["videoUrl"].as_str().unwrap();
                        let key = read(&json!(media::key_param(url).unwrap()));
                        assert_eq!(uploaded(h, &media::with_key_param(url, &key)), video);
                        let url = info["thumbUrl"].as_str().unwrap();
                        let key = read(&json!(media::key_param(url).unwrap()));
                        let poster = uploaded(h, &media::with_key_param(url, &key));
                        assert_eq!(&poster[..3], [0xff, 0xd8, 0xff]);
                    }
                }
            }
        }
    }
    // Nothing of it went the plain way.
    for r in h.http.requests() {
        let path = r.url.path();
        for plain in [
            "/photo_original/send",
            "/asyncfile/msg",
            "/voicemp3",
            "/sendmp3",
            "/api/message/gif",
            "/api/group/gif",
            "/api/message/link",
            "/api/group/sendlink",
            "/forward",
        ] {
            assert!(
                path.contains("/e2ee/") || !path.ends_with(plain),
                "{path} is a plain send"
            );
        }
    }
    // What the server can read of all of it holds nothing of what was sent.
    assert!(
        in_clear(h, &others.frames, b"isE2EE"),
        "the search reads params"
    );
    for secret in [
        &b"secret-photo-name"[..],
        b"secret-file-name",
        b"SECRET-CONTENT",
        b"secret-voice-name",
        b"SECRET-VOICE",
        b"secret-video-name",
        &video[..48],
        &picture[..48],
        b"secret-o.gif",
        b"secret-n.gif",
        b"secret-link",
        b"SecretTitle",
        b"SecretPerson",
        b"secret-avatar",
        b"SECRET-QR",
    ] {
        assert!(
            !in_clear(h, &others.frames, secret),
            "{} left in clear",
            String::from_utf8_lossy(secret)
        );
    }
}

/// Whether `what` can be read by the server: in an address, a header, a form field, the params
/// (opened with the session key), an uploaded part or its name, or a websocket frame.
pub(super) fn in_clear(h: &Harness, frames: &[Vec<u8>], what: &[u8]) -> bool {
    let has = |hay: &[u8]| hay.windows(what.len()).any(|w| w == what);
    let requests = h.http.requests();
    requests.iter().any(|r| {
        let fields: Vec<(String, String)> = r
            .url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .chain(r.form.iter().flatten().cloned())
            .collect();
        has(r.url.as_str().as_bytes())
            || r.headers.iter().any(|(_, v)| has(v.as_bytes()))
            || fields.iter().any(|(k, v)| {
                has(v.as_bytes())
                    || (k == "params"
                        && cipher()
                            .cipher()
                            .decrypt(v)
                            .is_ok_and(|p| has(p.as_bytes())))
            })
            || r.multipart
                .iter()
                .flat_map(|m| &m.parts)
                .any(|p| has(&p.data) || p.file_name.as_deref().is_some_and(|n| has(n.as_bytes())))
    }) || frames.iter().any(|f| has(f))
}

#[test]
fn every_kind_goes_encrypted_to_a_peer() {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, mut conn) = ready(&mine, &phone);
    uploads(&h);
    let mut others = Others {
        stores: vec![(PEER, phone)],
        named: 0,
        frames: Vec::new(),
    };
    send_all(&mut h, &mut conn, &mut others, &u3(), false);
}

/// The group `g1` of this account, `u2` and `u4`, whose members have sent their sender keys.
pub(super) fn group_of_three() -> (Harness, ServerConn, Others) {
    let (_, mine) = devices();
    let to_pc = Address::new(UID, 2);
    let mut others = Others {
        stores: Vec::new(),
        named: 0,
        frames: Vec::new(),
    };
    for uid in [SECOND, THIRD] {
        let mut s = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
        // Without the one-time prekey, which only one of the two could use.
        let mut bundle = mine.local.as_ref().unwrap().bundle().unwrap();
        bundle.prekey = None;
        s.build_session(&mut OsRng, &to_pc, &bundle, 1).unwrap();
        others.stores.push((uid, s));
    }
    let (h, mut conn) = ready(&mine, &others.stores[0].1);
    for (n, (uid, store)) in others.stores.iter_mut().enumerate() {
        let dist = store.own_distribution(&mut OsRng, "g1", uid, 0);
        let env = store.encrypt(&to_pc, &dist).unwrap().envelope;
        conn.push(
            561,
            0,
            &session_push(
                561,
                &format!("5{n}"),
                uid,
                0,
                &json!({"tId": "g1", "type": 2, "data": env}),
            ),
        );
        answer(&h, &mut conn, 545, &json!({}));
    }
    let mut h = h;
    h.run_until("the group's lock", |s, _| s.e2ee(&g1()).is_some());
    (h, conn, others)
}

#[test]
fn every_kind_goes_encrypted_to_a_group_of_three() {
    let (mut h, mut conn, mut others) = group_of_three();
    uploads(&h);
    send_all(&mut h, &mut conn, &mut others, &g1(), true);
}

/// A member's GIF, contact card, location and link arrive and are shown as what they are.
#[test]
fn what_a_member_sends_is_shown() {
    let (mut h, conn, mut others) = group_of_three();
    let tail = || Tail::Group {
        grid: "g1",
        client_id: 1,
    };
    let gif = GifFields {
        href: "https://g/o.gif".into(),
        thumb: "https://g/n.gif".into(),
        width: 4,
        height: 3,
        source: 1,
    };
    let store = others.get(THIRD);
    let mut enc = |p: &[u8]| store.group_encrypt(&mut OsRng, "g1", THIRD, 0, p);
    let gif = outgoing::gif(&mut enc, &gif, tail()).unwrap();
    let card = Forward::Contact {
        title: "An".into(),
        thumb: "https://a/av.jpg".into(),
        info: "{}".into(),
        href: "https://zalo.me/x".into(),
    };
    let card = outgoing::forward(&mut enc, &card, tail()).unwrap();
    let info: Value = serde_json::from_str(card.get("msgInfo").unwrap().as_str().unwrap()).unwrap();
    let place = Forward::Location {
        desc: "1".into(),
        title: "Home".into(),
        lat: 21.5,
        lon: 105.25,
    };
    let place = outgoing::forward(&mut enc, &place, tail()).unwrap();
    let place: Value =
        serde_json::from_str(place.get("msgInfo").unwrap().as_str().unwrap()).unwrap();
    let messages = [
        (
            "chat.gif",
            json!({"href": gif.get("href"), "thumb": gif.get("thumb"),
                   "params": gif.get("prmE2EE")}),
        ),
        (
            "chat.recommended",
            json!({"action": "recommened.user", "title": info["title"], "thumb": info["thumb"],
                   "description": info["desc"], "href": info["href"]}),
        ),
        (
            "chat.location.new",
            json!({"title": place["title"], "description": place["desc"],
                   "params": place["prmE2EE"]}),
        ),
    ];
    for (n, (msg_type, content)) in messages.into_iter().enumerate() {
        let id = format!("7{n}");
        conn.push(
            552,
            0,
            &json!({"groupMsgs": [{"msgId": id, "cliMsgId": id, "uidFrom": THIRD, "idTo": "g1",
                "msgType": msg_type, "content": content, "ts": format!("18000000004{n}0"),
                "cmd": 552, "e2ee": "{\"version\":0,\"compat_version\":0}",
                "paramsExt": {"platformType": 0}}]}),
        );
    }
    h.run_until("the three messages", |s, _| {
        s.messages(&g1()).is_some_and(|w| {
            let bodies: Vec<&MessageBody> = w.iter().map(|m| &m.body).collect();
            let gif = bodies.iter().any(|b| {
                matches!(b, MessageBody::Attachment(a) if a.url.as_deref() == Some("https://g/o.gif"))
            });
            let card = bodies
                .iter()
                .any(|b| matches!(b, MessageBody::Contact(c) if c.name == "An"));
            let place = bodies
                .iter()
                .any(|b| matches!(b, MessageBody::Location(l) if l.lat == "21.5"));
            gif && card && place
        })
    });
}

/// Messages of a plain group forwarded to an encrypted peer are sent again, encrypted.
#[test]
#[allow(clippy::too_many_lines)] // one exchange per kind
fn forwards_into_an_encrypted_chat_go_by_kind() {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, mut conn) = ready(&mine, &phone);
    uploads(&h);
    let mut others = Others {
        stores: vec![(PEER, phone)],
        named: 0,
        frames: Vec::new(),
    };
    let document = b"%PDF forwarded".to_vec();
    h.http
        .serve_bytes("https://plain.zdn.vn/doc", 200, document.clone());
    let messages = [
        (
            "61",
            "share.file",
            json!({"href": "https://plain.zdn.vn/doc", "title": "r.pdf"}),
        ),
        (
            "62",
            "chat.gif",
            json!({"href": "https://g/o.gif", "thumb": "https://g/n.gif",
                   "params": "{\"width\":4,\"height\":3}"}),
        ),
        (
            "63",
            "chat.location.new",
            json!({"title": "Home", "description": "1",
                   "params": "{\"latitude\":21.5,\"longitude\":105.25}"}),
        ),
        (
            "64",
            "chat.recommended",
            json!({"action": "recommened.misscall", "params": "{}"}),
        ),
    ];
    let items: Vec<Value> = messages
        .iter()
        .map(|(id, kind, content)| {
            json!({"msgId": id, "cliMsgId": format!("17000000000{id}"), "uidFrom": "u5",
                "idTo": "g1", "dName": "N", "msgType": kind, "content": content,
                "ts": format!("18000000000{id}")})
        })
        .collect();
    conn.push(521, 0, &json!({"lastActionId": "10", "groupMsgs": items}));
    h.run_until("the messages", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("64")).is_some())
    });
    let base = format!("{}/api/e2ee/pc/message", host(DomainType::ChatE2ee));
    for (n, (id, endpoint)) in [("61", "file"), ("62", "gif"), ("63", "forward")]
        .into_iter()
        .enumerate()
    {
        let url = format!("{base}/{endpoint}");
        let before = h.http.requests_to(&url).len();
        h.http
            .push_ok(&url, 200, &ok(&json!({"msgId": format!("{}", 940 + n)})));
        h.send(Command::Forward {
            conv: g1(),
            msg: MsgId::new(id),
            targets: vec![u3()],
            note: None,
            drop_caption: false,
        });
        let p = serve_until(&h, &mut conn, &mut others, &url, before);
        let list: Value = serde_json::from_str(p["listParams"].as_str().unwrap()).unwrap();
        let entry = list[0].clone();
        let store = others.get(PEER);
        let mut read = |v: &str| {
            String::from_utf8(
                store
                    .decrypt(&mut OsRng, &Address::new(UID, 2), v, 2)
                    .unwrap(),
            )
            .unwrap()
        };
        match n {
            0 => {
                let url = entry["fileUrl"].as_str().unwrap();
                let key = read(media::key_param(url).unwrap());
                assert_eq!(uploaded(&h, &media::with_key_param(url, &key)), document);
                assert_eq!(read(entry["fileName"].as_str().unwrap()), "r.pdf");
            }
            1 => assert_eq!(read(entry["href"].as_str().unwrap()), "https://g/o.gif"),
            _ => {
                assert_eq!(p["msgType"], 7);
                let info: Value = serde_json::from_str(entry["msgInfo"].as_str().unwrap()).unwrap();
                assert!(read(info["prmE2EE"].as_str().unwrap()).contains("21.5"));
                assert!(!entry.to_string().contains("21.5"));
            }
        }
        h.run_until("the row", |s, _| {
            s.messages(&u3()).is_some_and(|w| {
                w.by_server_id(&MsgId::new(format!("{}", 940 + n)))
                    .is_some()
            })
        });
    }
    // A call log has no encrypted form: refused, in words.
    h.send(Command::Forward {
        conv: g1(),
        msg: MsgId::new("64"),
        targets: vec![u3()],
        note: None,
        drop_caption: false,
    });
    h.run_until("the refusal", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::Forwarded { sent, failed }
                if sent.is_empty() && failed.len() == 1)
        })
    });
}

/// A file of an encrypted chat is saved decrypted; one that does not match its key is not
/// saved at all.
#[test]
fn an_encrypted_file_is_saved_decrypted() {
    let (mut h, _conn) = super::e2ee::restored_with(None);
    let (cipher, key) = media::encrypt(&mut OsRng, b"the report");
    let good = media::url_with_key("https://f.zdn.vn/good", &key);
    let bad = media::url_with_key("https://f.zdn.vn/bad", &key);
    let mut broken = cipher.clone();
    broken[0] ^= 1;
    h.http.serve_bytes("https://f.zdn.vn/good", 200, cipher);
    h.http.serve_bytes("https://f.zdn.vn/bad", 200, broken);
    for url in [&good, &bad] {
        h.send(Command::SaveFile {
            url: url.clone(),
            name: "r.txt".into(),
        });
    }
    h.run_until("both", |_, seen| {
        let saved = seen
            .iter()
            .any(|e| matches!(e, ClientEvent::FileDownloaded { url, .. } if *url == good));
        let failed = seen
            .iter()
            .any(|e| matches!(e, ClientEvent::FileFailed { url, .. } if *url == bad));
        saved && failed
    });
    let dir = h.dir.path().join("Downloads");
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["r.txt"], "no leftovers");
    assert_eq!(std::fs::read(dir.join("r.txt")).unwrap(), b"the report");
}

/// A group message that arrives before its sender's key is a placeholder that fills in.
#[test]
fn a_message_before_its_key_fills_in() {
    let (mut h, conn, mut others) = group_of_three();
    // A third member's chain the app has not seen: a new key for u4.
    let to_pc = Address::new(UID, 2);
    let store = others.get(THIRD);
    store.reset_own_sender_key("g1", THIRD, 0);
    let dist = store.own_distribution(&mut OsRng, "g1", THIRD, 0);
    let text = store
        .group_encrypt(&mut OsRng, "g1", THIRD, 0, "đến sớm".as_bytes())
        .unwrap();
    let key = store.encrypt(&to_pc, &dist).unwrap().envelope;
    conn.push(
        552,
        0,
        &json!({"groupMsgs": [{"msgId": "88", "cliMsgId": "88", "uidFrom": THIRD, "idTo": "g1",
            "msgType": "webchat", "content": text, "ts": "1800000000800", "cmd": 552,
            "e2ee": "{\"version\":0,\"compat_version\":0}", "paramsExt": {"platformType": 0}}]}),
    );
    let body = |s: &State| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("88")))
            .map(|m| m.body.preview_text())
    };
    h.run_until("the placeholder", |s, _| {
        body(s).is_some_and(|t| t != "đến sớm")
    });
    conn.push(
        561,
        0,
        &session_push(
            561,
            "77",
            THIRD,
            0,
            &json!({"tId": "g1", "type": 2, "data": key}),
        ),
    );
    h.run_until("the text", |s, _| body(s).is_some_and(|t| t == "đến sớm"));
    let last = h.state.conversation(&g1()).unwrap().last_message.clone();
    assert_eq!(last.unwrap().text, "đến sớm");
}
