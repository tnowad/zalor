//! The media rules of the original (docs/re/cache-system.md): the 404 negative cache, the
//! download index and avatar link renewal, against the scripted server.

use zalo_client::api::GetMiniProfiles;

use super::list_cache::{cache_file, first_cache, last_msgs_reply, warm};
use std::fs;
use std::path::Path;

use super::*;

fn done(seen: &[ClientEvent], n: usize, f: fn(&ClientEvent) -> bool) -> bool {
    seen.iter().filter(|e| f(e)).count() >= n
}

fn downloads_of(h: &Harness, url: &str) -> usize {
    h.http.downloads().iter().filter(|u| *u == url).count()
}

#[test]
fn a_media_url_that_answered_404_is_not_asked_again() {
    let (mut h, _conn) = restored();
    let gone = "https://f.test/media-rules/gone.jpg";
    h.http.serve_bytes(gone, 404, Vec::new());
    for n in 1..=2 {
        h.send(Command::FetchMedia { url: gone.into() });
        h.run_until("the failure", |_, seen| {
            done(seen, n, |e| matches!(e, ClientEvent::MediaFailed { .. }))
        });
    }
    assert_eq!(downloads_of(&h, gone), 1, "the second ask never left");
    // A user-started download is the original's `Manual` and goes out regardless.
    h.http.serve_bytes(gone, 404, Vec::new());
    h.send(Command::SaveFile {
        url: gone.into(),
        name: "x.jpg".into(),
    });
    h.run_until("the file failure", |_, seen| {
        done(seen, 1, |e| matches!(e, ClientEvent::FileFailed { .. }))
    });
    assert_eq!(downloads_of(&h, gone), 2);
}

#[test]
fn file_and_picture_downloads_report_their_bytes() {
    let (mut h, _conn) = restored();
    let file = "https://f.test/media-rules/progress.zip";
    h.http.serve_bytes(file, 200, vec![7u8; 5000]);
    h.send(Command::SaveFile {
        url: file.into(),
        name: "progress.zip".into(),
    });
    h.run_until("the file", |_, seen| {
        done(seen, 1, |e| matches!(e, ClientEvent::FileDownloaded { .. }))
    });
    let progress: Vec<(u64, Option<u64>)> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            ClientEvent::FileProgress { url, done, total } if url == file => Some((*done, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(progress.last(), Some(&(5000, Some(5000))), "{progress:?}");

    // A picture over the threshold reports too; a small one does not.
    let big = "https://f.test/media-rules/big.jpg";
    let small = "https://f.test/media-rules/small.jpg";
    h.http.serve_bytes(big, 200, vec![1u8; 64 * 1024]);
    h.http.serve_bytes(small, 200, vec![1u8; 100]);
    for url in [big, small] {
        h.send(Command::FetchMedia { url: url.into() });
    }
    h.run_until("both pictures", |_, seen| {
        done(seen, 2, |e| matches!(e, ClientEvent::MediaLoaded { .. }))
    });
    let reported = |which: &str| {
        h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::MediaProgress { url, .. } if url == which))
    };
    assert!(reported(big));
    assert!(!reported(small));
}

#[test]
fn cancelling_a_download_that_is_not_running_still_answers() {
    let (mut h, _conn) = restored();
    let url = "https://f.test/media-rules/never-started.bin";
    h.send(Command::CancelDownload { url: url.into() });
    h.run_until("the answer", |_, seen| {
        done(seen, 1, |e| matches!(e, ClientEvent::FileCancelled { .. }))
    });
}

#[test]
fn a_downloaded_file_is_reopened_without_downloading_again() {
    let (mut h, _conn) = restored();
    let url = "https://f.test/media-rules/report.pdf";
    h.http.serve_bytes(url, 200, b"%PDF-1.4 hello".to_vec());
    for n in 1..=2 {
        h.send(Command::OpenFile {
            url: url.into(),
            name: "report.pdf".into(),
        });
        h.run_until("the file", |_, seen| {
            done(seen, n, |e| matches!(e, ClientEvent::FileDownloaded { .. }))
        });
    }
    assert_eq!(downloads_of(&h, url), 1, "one download for two opens");
    let paths: Vec<String> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            ClientEvent::FileDownloaded { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(paths[0], paths[1]);
    assert!(
        paths[0].contains(&format!("media/{UID}/ZaloDownloads")),
        "{}",
        paths[0]
    );
    assert_eq!(fs::read(&paths[0]).unwrap(), b"%PDF-1.4 hello");

    // Saving copies the indexed file into the downloads folder, still without a request;
    // a second save finds the copy there.
    for n in 1..=2 {
        h.send(Command::SaveFile {
            url: url.into(),
            name: "report.pdf".into(),
        });
        h.run_until("the save", |_, seen| {
            done(seen, n + 2, |e| {
                matches!(e, ClientEvent::FileDownloaded { .. })
            })
        });
    }
    assert_eq!(downloads_of(&h, url), 1);
    let saved: Vec<String> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            ClientEvent::FileDownloaded { path, opened, .. } if !opened => Some(path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0], saved[1], "the second save reuses the first");
    assert!(saved[0].contains("Downloads"), "{}", saved[0]);
}

#[test]
fn an_avatar_about_to_expire_is_renewed_in_the_cached_friend_list() {
    let mut cache = first_cache();
    cache["friends"] = json!([
        {"userId": "u3", "displayName": "Ba", "avatar": "https://a.test/u3.jpg?time=1"},
        {"userId": "u4", "displayName": "Bốn", "avatar": "https://a.test/u4.jpg?time=99999999999"},
    ]);
    let fresh = "https://a.test/u3.jpg?time=99999999999&key=new";
    let mut h = warm(&cache, |http| {
        last_msgs_reply(http);
        // By route: the other list calls of the start-up would take a queued reply.
        http.route(&url::<GetMiniProfiles>(), move |_| {
            Ok(reply(ok(
                &json!({"u3": {"userId": "u3", "avatar": fresh, "type": 0}}),
            )))
        });
    });
    h.run_until("the renewed avatar", |s, _| {
        s.profile(&UserId::new("u3"))
            .is_some_and(|p| p.avatar_url.as_deref() == Some(fresh))
    });
    // Only the expiring user was asked for.
    let asked = h.http.requests_to(&url::<GetMiniProfiles>());
    assert_eq!(asked.len(), 1);
    assert_eq!(params(&asked[0])["friend_ids"], json!(["u3"]));
    let stored = wait_for_friend_avatar(h.dir.path(), fresh);
    assert_eq!(
        stored["friends"][1]["avatar"],
        "https://a.test/u4.jpg?time=99999999999"
    );
}

fn wait_for_friend_avatar(dir: &Path, avatar: &str) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(bytes) = fs::read(cache_file(dir))
            && let Ok(v) = serde_json::from_slice::<Value>(&bytes)
            && v["friends"][0]["avatar"] == avatar
        {
            return v;
        }
        assert!(
            Instant::now() < deadline,
            "the renewed avatar was never stored"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn sticker_packs_come_from_the_store_while_the_list_version_is_unchanged() {
    use zalo_client::api::composer::{GetMyStickerPacks, GetStickerPackInfo};
    let version = Arc::new(Mutex::new(json!(3)));
    let (mut h, _conn) = restored();
    let v = version.clone();
    h.http.route(&url::<GetMyStickerPacks>(), move |_| {
        let version = v.lock().unwrap().clone();
        Ok(reply(encrypted(
            &json!({"sticker_cates": [7], "version": version}),
        )))
    });
    h.http.route(&url::<GetStickerPackInfo>(), |_| {
        Ok(reply(encrypted(
            &json!({"name": "Gấu", "iconUrl": "https://s.test/7.png"}),
        )))
    });
    let loaded = |n: usize| {
        move |_: &State, seen: &[ClientEvent]| {
            done(seen, n, |e| matches!(e, ClientEvent::StickerPacksLoaded(_)))
        }
    };
    for n in 1..=2 {
        h.send(Command::LoadStickerPacks);
        h.run_until("the packs", loaded(n));
    }
    assert_eq!(h.http.requests_to(&url::<GetMyStickerPacks>()).len(), 2);
    assert_eq!(
        h.http.requests_to(&url::<GetStickerPackInfo>()).len(),
        1,
        "the second load came from the store"
    );
    // A new list version is read again.
    *version.lock().unwrap() = json!(4);
    h.send(Command::LoadStickerPacks);
    h.run_until("the packs", loaded(3));
    assert_eq!(h.http.requests_to(&url::<GetStickerPackInfo>()).len(), 2);
}

fn sprite_detail(id: u64) -> Value {
    json!({
        "id": id, "cateId": 7, "type": 7, "text": "",
        "stickerUrl": format!("https://s.test/{id}.png"),
        "stickerSpriteUrl": format!("https://s.test/sprite/{id}.png"),
        "stickerWebpUrl": null, "totalFrames": 8, "duration": 90, "fkey": 2, "checksum": null,
    })
}

#[test]
fn a_received_stickers_detail_has_its_sprite_and_is_asked_for_once() {
    use zalo_client::api::composer::GetStickerDetail;
    let (mut h, _conn) = restored();
    h.http.route(&url::<GetStickerDetail>(), |req| {
        let id = params(req)["sid"].as_u64().unwrap();
        Ok(reply(encrypted(&sprite_detail(id))))
    });
    let loaded = |n: usize| {
        move |_: &State, seen: &[ClientEvent]| {
            done(seen, n, |e| matches!(e, ClientEvent::StickerLoaded(_)))
        }
    };
    h.send(Command::LoadSticker { cate_id: 7, id: 21 });
    h.run_until("the detail", loaded(1));
    let sticker = h.state.composer().sticker(21).expect("kept").clone();
    assert_eq!(
        (sticker.total_frames, sticker.interval_ms, sticker.fkey),
        (8, 90, 2)
    );
    assert_eq!(
        sticker.sprite_url.as_deref(),
        Some("https://s.test/sprite/21.png")
    );
    // The second ask is answered from the store.
    h.send(Command::LoadSticker { cate_id: 7, id: 21 });
    h.run_until("the detail again", loaded(2));
    assert_eq!(h.http.requests_to(&url::<GetStickerDetail>()).len(), 1);
}

#[test]
fn typed_keywords_load_suggestions_and_a_suggested_send_names_its_keyword() {
    use zalo_client::api::composer::{
        GetStickerDetail, GetStickerSuggestKeywords, SuggestStickers,
    };
    use zalo_client::api::unverified::SendSticker;
    let (mut h, _conn) = restored();
    h.http.route(&url::<GetStickerSuggestKeywords>(), |_| {
        Ok(reply(encrypted(
            &json!({"keywords": ["xin chào", "hello"], "word_search": 2}),
        )))
    });
    h.http.route(&url::<SuggestStickers>(), |req| {
        assert_eq!(params(req)["keyword"], "hello");
        Ok(reply(encrypted(&json!({"sugg_sticker": [
            {"sticker_id": 31, "cate_id": 7, "type": 7},
            {"sticker_id": 32, "cate_id": 7, "type": 7},
        ], "sugg_gif": []}))))
    });
    h.http.route(&url::<GetStickerDetail>(), |req| {
        let id = params(req)["sid"].as_u64().unwrap();
        Ok(reply(encrypted(&sprite_detail(id))))
    });
    h.send(Command::LoadSuggestKeywords);
    h.run_until("the keywords", |s, _| {
        s.composer().suggestion_keyword("Hello").is_some()
    });
    h.send(Command::SuggestStickers {
        keyword: "hello".into(),
    });
    h.run_until("the suggestions", |s, _| {
        s.composer().suggested_stickers("hello").len() == 2
    });
    let first = h.state.composer().suggested_stickers("hello")[0].clone();
    assert_eq!(first.id, 31);
    assert_eq!(first.total_frames, 8);

    h.http
        .push_ok(&url::<SendSticker>(), 200, &ok(&json!({"msgId": "910"})));
    let sent = h
        .state
        .send_sticker(
            &u3(),
            first,
            zalor_model::StickerSource::Suggestion {
                keyword: "hello".into(),
            },
            Timestamp(1_800_000_000_000),
        )
        .unwrap();
    h.send(sent);
    h.run_until("the send", |_, seen| {
        done(seen, 1, |e| matches!(e, ClientEvent::SendAcked { .. }))
    });
    let asked = h.http.requests_to(&url::<SendSticker>());
    let p = params(&asked[0]);
    assert_eq!(p["stickerId"], 31);
    assert_eq!(p["cateId"], 7);
    assert_eq!(p["zsource"], 101);
    assert_eq!(p["suggestKeyword"], "hello");

    // The sent sticker is the first of the recent list the next time the panel opens.
    h.send(Command::LoadStickerPacks);
    h.run_until("the recent list", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::RecentStickersLoaded(r)
                if r.first().is_some_and(|s| s.id == 31 && s.total_frames == 8))
        })
    });
}
