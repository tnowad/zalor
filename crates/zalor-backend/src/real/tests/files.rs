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
    assert!(zalor_model::origin::probe::marked(&opened));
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
    assert!(zalor_model::origin::probe::marked(std::path::Path::new(
        &path
    )));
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

/// Saving a file of an encrypted chat leaves the file in the user's folder and nothing of the
/// work beside it, whether it is decrypted now or copied from a decrypted copy.
#[test]
fn saving_a_decrypted_file_leaves_no_working_copy() {
    let (mut h, _conn) = restored();
    let bare = "https://video.test/e2ee/doc";
    let (sealed, key) = zalo_e2ee::media::encrypt(&mut rand_core::OsRng, b"%PDF private");
    let url = zalo_e2ee::media::url_with_key(bare, &key);
    h.http.serve_bytes(bare, 200, sealed.clone());
    // Opened first, into zalor's folder: the save then copies that decrypted copy. The other
    // key of the same bytes is downloaded and decrypted by the save itself.
    let fresh = zalo_e2ee::media::url_with_key("https://video.test/e2ee/other", &key);
    h.http
        .serve_bytes("https://video.test/e2ee/other", 200, sealed);
    let open = h.state.open_file(&url, "a.pdf").expect("an open command");
    h.send(open);
    h.run_until("opened", |s, _| !s.is_downloading(&url));
    for (url, name) in [(&url, "a.pdf"), (&fresh, "b.pdf")] {
        let command = h.state.save_file(url, name).expect("a save command");
        h.send(command);
        h.run_until("saved", |s, _| !s.is_downloading(url));
    }
    let downloads = h.dir.path().join("Downloads");
    let mut names: Vec<String> = std::fs::read_dir(&downloads)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["a.pdf", "b.pdf"]);
    for name in names {
        assert_eq!(
            std::fs::read(downloads.join(name)).unwrap(),
            b"%PDF private"
        );
    }
    // `b.pdf` was decrypted into place, not written from memory.
    assert!(zalor_model::origin::probe::marked(&downloads.join("b.pdf")));
    let notes = h.dir.path().join("partial-downloads");
    assert_eq!(std::fs::read_dir(notes).unwrap().count(), 0);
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

/// The files of the account under the data folder, but for the E2EE keys, which stay.
fn account_files(dir: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "e2ee" {
            continue;
        }
        if entry.path().is_dir() {
            found.extend(account_files(&entry.path()));
        } else if name.contains(UID) {
            found.push(entry.path().display().to_string());
        }
    }
    found.sort();
    found
}

/// Loads the stickers of a pack and the to-do board, holding both answers until `meanwhile` is
/// done.
fn answered_late(meanwhile: impl FnOnce(&mut Harness)) -> Harness {
    use zalo_client::api::composer::GetPackStickers;
    use zalo_client::api::todo::VerifyTodos;

    let (mut h, _conn) = restored();
    h.http.route(&url::<GetPackStickers>(), |_| {
        Ok(reply(encrypted(&json!([]))))
    });
    h.http.route(&url::<VerifyTodos>(), |_| {
        Ok(reply(encrypted(&json!({"scrollId": "", "data": []}))))
    });
    let stickers = h.http.hold(&url::<GetPackStickers>());
    let todos = h.http.hold(&url::<VerifyTodos>());
    h.send(Command::LoadStickers { pack: 7 });
    h.send(Command::Todo(zalor_model::TodoCommand::Load));
    let deadline = Instant::now() + WAIT;
    while h.http.requests_to(&url::<GetPackStickers>()).is_empty()
        || h.http.requests_to(&url::<VerifyTodos>()).is_empty()
    {
        assert!(Instant::now() < deadline, "the calls did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    meanwhile(&mut h);
    let _ = stickers.send(());
    let _ = todos.send(());
    h
}

/// Answers that arrive after sign-out are not written down.
#[test]
fn a_late_answer_after_sign_out_writes_nothing() {
    // The control: signed in, these answers are written.
    let h = answered_late(|_| {});
    let deadline = Instant::now() + WAIT;
    while account_files(h.dir.path())
        .iter()
        .filter(|f| f.contains("sticker") || f.contains("todo"))
        .count()
        < 2
    {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            account_files(h.dir.path())
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let h = answered_late(|h| {
        h.send(Command::Logout);
        h.run_until("signed out", |s, _| {
            matches!(s.session(), ModelSession::SignedOut)
        });
        // Taken only once the removal of the signed-out account has ended.
        h.send(Command::StartQrLogin);
        h.run_until("the login to fail", |_, seen| {
            seen.iter()
                .any(|e| matches!(e, ClientEvent::LoginFailed { .. }))
        });
    });
    assert_eq!(account_files(h.dir.path()), Vec::<String>::new());
    // Nor does the model, forgetting the account, hear of them.
    while let Ok(event) = h.events.try_recv() {
        assert!(
            !matches!(
                event,
                ClientEvent::StickersLoaded { .. } | ClientEvent::Todo(_)
            ),
            "a late event"
        );
    }
}

/// The session is saved again when a setting it lacks arrives: not after sign-out.
#[test]
fn a_late_setting_does_not_bring_the_session_back() {
    let device = device();
    let mut session = stored_session(&device);
    session.task_setting = None;
    let server_info = format!("{AUTH}/api/login/getServerInfo");
    let mut release = None;
    let mut h = Harness::start(Some(session), &device, |http| {
        release = Some(http.hold(&server_info));
        http.route(&server_info, |_| {
            Ok(reply(ok(&json!({
                "zpw_service_map_v3": service_map(),
                "setttings": {"features": {"task_setting": {"enable_feature": 1}}},
            }))))
        });
        me_reply(http);
        chat_list_replies(http);
    });
    let deadline = Instant::now() + WAIT;
    while h.http.requests_to(&server_info).is_empty() {
        assert!(Instant::now() < deadline, "the setting was not asked for");
        std::thread::sleep(Duration::from_millis(5));
    }
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    let _ = release.expect("held").send(());
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        h.store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    );
}

/// The sweep does not follow links out of zalor's folders.
#[cfg(unix)]
#[test]
fn the_sweep_does_not_follow_links() {
    let dir = TempDir::new("zalor-sweep-links");
    let outside = dir.path().join("outside");
    let old = std::time::SystemTime::now() - Duration::from_hours(48);
    let part = outside.join("ZaloDownloads").join(".zalor-Ab12cd.part");
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::File::create(&part)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let media = dir.path().join("root").join("media");
    std::fs::create_dir_all(media.join("2")).unwrap();
    // An account folder, a downloads folder and a file that are links.
    std::os::unix::fs::symlink(&outside, media.join("1")).unwrap();
    std::os::unix::fs::symlink(part.parent().unwrap(), media.join("2/ZaloDownloads")).unwrap();
    std::fs::create_dir_all(media.join("3/ZaloDownloads")).unwrap();
    let link = media.join("3/ZaloDownloads/.zalor-Zz99yy.part");
    std::os::unix::fs::symlink(&part, &link).unwrap();
    crate::real::files::sweep_partial(&dir.path().join("root"));
    assert!(part.exists());
    assert!(link.symlink_metadata().is_ok());
}
