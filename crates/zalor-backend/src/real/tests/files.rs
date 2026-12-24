//! Pictures, files, videos and what sign-out leaves.

use super::*;

#[test]
fn media_is_downloaded_with_the_session_transport() {
    let (mut h, _conn) = restored();
    let ok_url = "https://ava.test/a.jpg";
    let missing = "https://ava.test/missing.jpg";
    h.http.serve_bytes(ok_url, 200, vec![0xff, 0xd8, 0xff]);
    h.http.serve_bytes(missing, 404, Vec::new());
    for url in [ok_url, missing, "file:///etc/passwd"] {
        let command = h.state.request_media(url).expect("a fetch command");
        h.send(command);
    }
    h.run_until("media answered", |s, _| {
        [ok_url, missing, "file:///etc/passwd"]
            .iter()
            .all(|u| !matches!(s.media(u), Some(zalor_model::Media::Pending)))
    });
    assert_eq!(
        h.state.take_media(ok_url).as_deref(),
        Some(&[0xff, 0xd8, 0xff][..])
    );
    assert_eq!(h.state.media(missing), Some(&zalor_model::Media::Failed));
    assert_eq!(
        h.state.media("file:///etc/passwd"),
        Some(&zalor_model::Media::Failed)
    );
    assert!(!h.http.downloads().iter().any(|u| u.starts_with("file:")));
}

/// A photo stored as JPEG XL on Zalo's CDN is fetched as JPEG: history in the live shape gives
/// an image body whose URL the fake transport serves as JPEG bytes.
#[test]
fn jxl_photos_are_fetched_as_jpeg() {
    let (mut h, _conn) = restored();
    let jpeg = "https://photo.test/gr/jpg/a/p.jpg";
    h.http.serve_bytes(jpeg, 200, vec![0xff, 0xd8, 0xff, 0xe0]);
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(
            &[live_shaped_item(
                "5003",
                "u2",
                &json!({"title": "", "href": "https://photo.test/gr/jxl/a/p.jxl",
                        "thumb": "https://photo.test/gr/jxl/a/p.jxl",
                        "params": "{\"width\":640,\"height\":480,\"convertible\":\"jxl\"}"}),
                "chat.photo",
            )],
            0,
            0,
            "5003",
        ),
    );
    open(&mut h, &g1());
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 1)
    });
    let window = h.state.messages(&g1()).unwrap();
    let zalor_model::MessageBody::Attachment(a) = &window.last().unwrap().body else {
        panic!("the photo is an attachment")
    };
    assert_eq!(
        a.kind,
        zalor_model::AttachmentKind::Image {
            width: 640,
            height: 480
        }
    );
    let preview = a.preview_url().unwrap().to_owned();
    assert_eq!(preview, jpeg);
    let command = h.state.request_media(&preview).expect("a fetch command");
    h.send(command);
    h.run_until("photo loaded", |s, _| {
        matches!(s.media(jpeg), Some(zalor_model::Media::Loaded(_)))
    });
    assert!(h.http.downloads().iter().all(|u| !u.contains(".jxl")));
}

/// Open downloads into the open folder (and would hand the file to the system); Save into the
/// downloads folder under a unique, safe name; failures become errors.
#[test]
fn files_are_opened_and_saved() {
    let (mut h, _conn) = restored();
    let video = "https://video.test/no/a/b";
    let gone = "https://file.test/gone";
    h.http.serve_bytes(video, 200, b"mp4 bytes".to_vec());
    h.http.serve_bytes(gone, 404, Vec::new());
    let open = h
        .state
        .open_file(video, "video.mp4")
        .expect("an open command");
    assert_eq!(
        h.state.open_file(video, "video.mp4"),
        None,
        "one download at a time"
    );
    assert!(h.state.is_downloading(video));
    h.send(open);
    h.run_until("opened", |s, _| !s.is_downloading(video));
    let opened = h
        .dir
        .path()
        .join("media")
        .join(UID)
        .join("ZaloDownloads")
        .join("video.mp4");
    assert_eq!(std::fs::read(&opened).unwrap(), b"mp4 bytes");
    assert_eq!(h.state.info(), None, "opening says nothing");

    let save = h
        .state
        .save_file(video, "../báo cáo.mp4")
        .expect("a save command");
    h.send(save);
    h.run_until("saved", |s, _| !s.is_downloading(video));
    let saved = h.dir.path().join("Downloads").join("_báo cáo.mp4");
    assert_eq!(std::fs::read(&saved).unwrap(), b"mp4 bytes");
    assert!(h.state.info().is_some_and(|i| i.contains("báo cáo.mp4")));

    let failing = h.state.save_file(gone, "x.pdf").expect("a save command");
    h.send(failing);
    h.run_until("failed", |s, _| !s.is_downloading(gone));
    assert!(
        h.state
            .last_error()
            .is_some_and(|e| e.contains("no longer on Zalo"))
    );
}

/// The in-app player's download lands in a temp file of its own with progress; a missing video
/// fails with a reason; the file is the caller's to delete.
#[test]
fn videos_download_to_a_temp_file_for_the_player() {
    let (mut h, _conn) = restored();
    let video = "https://video.test/no/clip";
    let gone = "https://video.test/gone";
    h.http.serve_bytes(video, 200, b"mp4 bytes".to_vec());
    h.http.serve_bytes(gone, 404, Vec::new());
    let command = h.state.request_video(video).expect("a fetch command");
    h.send(command);
    h.run_until("video ready", |s, _| {
        matches!(s.video(video), Some(zalor_model::VideoLoad::Ready(_)))
    });
    assert!(
        h.seen.iter().any(|e| matches!(
            e,
            ClientEvent::VideoProgress {
                done: 9,
                total: Some(9),
                ..
            }
        )),
        "a final progress report"
    );
    let Some(zalor_model::VideoLoad::Ready(path)) = h.state.video(video).cloned() else {
        panic!("ready")
    };
    assert!(path.starts_with(h.dir.path().join("open").join("video").to_str().unwrap()));
    assert_eq!(std::fs::read(&path).unwrap(), b"mp4 bytes");
    assert_eq!(h.state.forget_video(video).as_deref(), Some(path.as_str()));

    let command = h.state.request_video(gone).expect("a fetch command");
    h.send(command);
    h.run_until("video failed", |s, _| {
        matches!(s.video(gone), Some(zalor_model::VideoLoad::Failed(_)))
    });
    let Some(zalor_model::VideoLoad::Failed(reason)) = h.state.video(gone) else {
        panic!("failed")
    };
    assert!(reason.contains("no longer on Zalo"), "{reason}");
}

#[test]
fn e2ee_videos_are_fetched_without_their_key_and_decrypted() {
    let (mut h, _conn) = restored();
    let bare = "https://video.test/e2ee/clip";
    let (sealed, key) = zalo_e2ee::media::encrypt(&mut rand_core::OsRng, b"plain mp4");
    let video = zalo_e2ee::media::url_with_key(bare, &key);
    h.http.serve_bytes(bare, 200, sealed);
    let command = h.state.request_video(&video).expect("a fetch command");
    h.send(command);
    h.run_until("video ready", |s, _| {
        matches!(s.video(&video), Some(zalor_model::VideoLoad::Ready(_)))
    });
    let Some(zalor_model::VideoLoad::Ready(path)) = h.state.video(&video).cloned() else {
        panic!("ready")
    };
    assert_eq!(std::fs::read(&path).unwrap(), b"plain mp4");
    assert!(h.http.downloads().iter().all(|u| !u.contains("e2esession")));
}

#[test]
fn logout_forgets_the_session_locally() {
    let (mut h, _conn) = restored();
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    assert!(
        h.store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    );
    assert!(
        h.state
            .last_error()
            .is_some_and(|e| e.contains("not revoked"))
    );
}
