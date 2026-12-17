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
