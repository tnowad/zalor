use super::*;

/// A platform that records what it was asked.
#[derive(Default)]
pub(crate) struct Recorder(Mutex<Vec<String>>);

impl Recorder {
    pub(crate) fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    fn add(&self, call: String) {
        self.0.lock().unwrap().push(call);
    }
}

impl Platform for Recorder {
    fn pick(&self, kind: PickKind, done: Sender<Vec<PathBuf>>) {
        self.add(format!("pick {kind:?}"));
        let _ = done.send(Vec::new());
    }
    fn export(&self, file: &Path, to: ExportTo) {
        self.add(format!("export {} {to:?}", file.display()));
    }
    fn open_file(&self, file: &Path) {
        self.add(format!("open {}", file.display()));
    }
    fn share_file(&self, file: &Path) {
        self.add(format!("share {}", file.display()));
    }
    fn open_url(&self, url: &str) {
        self.add(format!("url {url}"));
    }
    fn copy_text(&self, text: &str) {
        self.add(format!("text {text}"));
    }
    fn copy_image(&self, png: &[u8]) {
        self.add(format!("image {}", png.starts_with(b"\x89PNG")));
    }
    fn discard(&self, files: &[PathBuf]) {
        self.add(format!("discard {}", files.len()));
    }
    fn hide_overlays(&self, on: bool) -> bool {
        self.add(format!("overlays hidden {on}"));
        true
    }
}

const OWN: &str = "io.github.tnowad.zalor";

#[test]
fn only_other_apps_content_uris_are_read() {
    assert!(allowed_content_uri(
        "content://media/external/images/1",
        OWN
    ));
    assert!(allowed_content_uri(
        "content://0@com.example.docs/a%2Fb",
        OWN
    ));
    assert!(allowed_content_uri(
        "content://io.github.tnowad.zalorx/a",
        OWN
    ));
    for bad in [
        "file:///data/data/io.github.tnowad.zalor/files/session.json",
        "content://io.github.tnowad.zalor.files/shared/out/x",
        "content://0@io.github.tnowad.zalor.files/x",
        "content://IO.GitHub.Tnowad.Zalor.files/x",
        "content://io.github.tnowad.zalor/x",
        "content://io.github.tnowad.zalor%2Efiles/x",
        "content:///x",
        "content:x",
        "http://example.com/a",
        "",
    ] {
        assert!(!allowed_content_uri(bad, OWN), "{bad}");
    }
}

#[test]
fn shared_names_cannot_leave_their_folder_or_overflow() {
    for (given, ext, expected) in [
        ("../../files/session.json", "", "session.json"),
        ("..\\..\\a.txt", "", "a.txt"),
        ("/etc/passwd", "", "passwd"),
        ("..", "", "download"),
        ("", "jpg", "download.jpg"),
        ("a\0b\n.pdf", "", "a_b_.pdf"),
        ("photo", "jpg", "photo.jpg"),
        ("photo.png", "jpg", "photo.png"),
        ("x", "../sh", "x.sh"),
        ("invoice\u{202e}fdp.exe", "", "invoice_fdp.exe"),
        (".hidden", "", "hidden"),
    ] {
        assert_eq!(safe_file_name(given, ext), expected, "{given:?}");
    }
    let long = format!("{}.mp4", "ảnh".repeat(200));
    let name = safe_file_name(&long, "");
    assert!(name.len() <= 200, "{}", name.len());
    assert_eq!(zalor_model::storage::extension_of(&name), "mp4");
    let dotless = safe_file_name(&"ệ".repeat(400), "");
    assert!(dotless.len() <= 200 && !dotless.is_empty());
}

#[test]
fn a_long_name_from_another_app_is_cut_between_letters() {
    // A letter with two combining marks, and a family emoji: several code points each.
    for unit in [
        "e\u{323}\u{302}",
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
    ] {
        for (given, ext, suffix) in [
            (format!("{}.exe", unit.repeat(100)), "", ".exe"),
            (unit.repeat(100), "pdf", ".pdf"),
            (unit.repeat(100), "", ""),
        ] {
            let name = safe_file_name(&given, ext);
            assert!(name.len() <= 200, "{}", name.len());
            let stem = name.strip_suffix(suffix).expect("the extension is kept");
            assert_eq!(stem.len() % unit.len(), 0, "cut inside a letter");
            assert_eq!(stem, unit.repeat(stem.len() / unit.len()));
        }
    }
    // A risky type stays one however long the name is, and no cut makes a new extension.
    let risky = safe_file_name(&format!("{}.pdf.exe", "a".repeat(300)), "pdf");
    assert_eq!(zalor_model::storage::extension_of(&risky), "exe");
    let hidden = safe_file_name(&format!("a.jpg{}", " x".repeat(200)), "");
    assert_eq!(zalor_model::storage::extension_of(&hidden), "unknown");
}

#[test]
fn shared_text_is_trimmed_and_capped() {
    assert_eq!(shared_text("  hi \n"), Some("hi".to_owned()));
    assert_eq!(shared_text(" \n "), None);
    let long = "é".repeat(MAX_SHARED_TEXT + 5);
    assert_eq!(shared_text(&long).unwrap().chars().count(), MAX_SHARED_TEXT);
}

#[test]
fn copies_and_links_go_to_the_platform() {
    let ctx = Context::default();
    let platform = Arc::new(Recorder::default());
    ctx.add_plugin(RouteOutput(platform.clone()));
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.ctx()
            .copy_image(egui::ColorImage::new([1, 1], vec![egui::Color32::RED]));
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab("https://example.com"));
        ui.ctx().open_url(egui::OpenUrl::new_tab("file:///data/x"));
        // As egui's label selection does: after the app has drawn.
        ui.ctx().on_end_pass(
            "late copy",
            Arc::new(|ui: &mut egui::Ui| ui.ctx().copy_text("secret".to_owned())),
        );
    });
    assert_eq!(
        platform.calls(),
        ["image true", "url https://example.com", "text secret"]
    );
    assert!(output.platform_output.commands.is_empty());
    output.textures_delta.clear();
}

#[test]
fn pasted_pictures_are_decoded_within_limits() {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    assert_eq!(decode_pasted(&png).unwrap().size, [3, 2]);
    assert!(decode_pasted(b"not a picture").is_none());
    assert!(decode_pasted(&vec![0; MAX_PASTED_IMAGE_BYTES + 1]).is_none());
}

#[test]
fn sent_copies_are_released_when_their_uploads_end() {
    use zalor_model::{Account, ClientEvent, Conversation, ConversationKind, UserId};
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "me".into(),
        phone: None,
        avatar_url: None,
    }));
    let (a, b) = (ConvId::new("a"), ConvId::new("b"));
    state.apply(ClientEvent::ConversationsLoaded(
        [&a, &b]
            .map(|id| {
                Conversation::new(
                    id.clone(),
                    ConversationKind::Direct {
                        peer: UserId::new(id.as_str()),
                    },
                    "x",
                )
            })
            .into(),
    ));
    let file = PathBuf::from("/in/1/a.bin");
    let mut sent = SentCopies::default();
    let mut ids = Vec::new();
    for conv in [&a, &b] {
        let source = zalor_model::MediaSource::Path(file.clone());
        let Some(zalor_model::Command::Attach(zalor_model::AttachCommand::SendFiles {
            items, ..
        })) = state.send_files(conv, vec![(source, 1)], zalor_model::Timestamp(1))
        else {
            panic!("no upload");
        };
        ids.push(items[0].local_id);
        sent.add(conv, std::slice::from_ref(&file));
    }
    assert!(sent.take_done(&state).is_empty());
    let fail = |state: &mut State, conv: &ConvId, local_id| {
        state.apply(ClientEvent::SendFailed {
            conv: conv.clone(),
            local_id,
            reason: "x".into(),
        });
    };
    fail(&mut state, &a, ids[0]);
    assert!(
        sent.take_done(&state).is_empty(),
        "still going to the other"
    );
    fail(&mut state, &b, ids[1]);
    assert_eq!(sent.take_done(&state), [file]);
}

#[test]
fn a_share_waits_only_so_long_for_a_sign_in() {
    let share = |name: &str| Share {
        files: vec![PathBuf::from(name)],
        text: None,
        target: None,
        from: None,
    };
    let names = |shares: &[Share]| shares.len();
    // Arrived while signed in (and perhaps locked): it does not expire.
    let mut shares = Shares::default();
    shares.push(share("a"), 1_000);
    let (taken, gone) = shares.take(1_000 + 10 * SIGNED_OUT_SHARE_MS);
    assert_eq!((names(&taken), gone.len()), (1, 0));

    // Signed out: kept for the time, then dropped with its files.
    shares.push(share("b"), 1_000);
    let (gone, next) = shares.wait_signed_out(2_000);
    assert!(gone.is_empty());
    assert_eq!(next, Some(SIGNED_OUT_SHARE_MS - 1_000));
    shares.push(share("c"), 60_000);
    let (gone, _) = shares.wait_signed_out(1_000 + SIGNED_OUT_SHARE_MS);
    assert_eq!(gone, [PathBuf::from("b")]);
    let (taken, gone) = shares.take(60_000 + SIGNED_OUT_SHARE_MS);
    assert_eq!((names(&taken), gone), (0, vec![PathBuf::from("c")]));

    // A clock set back keeps nothing, and signing out forgets all.
    shares.push(share("d"), 500_000);
    assert_eq!(shares.wait_signed_out(1_000).0, [PathBuf::from("d")]);
    shares.push(share("e"), 1_000);
    assert_eq!(shares.clear(), [PathBuf::from("e")]);
}

#[test]
fn native_methods_do_not_use_the_logging_policies_of_the_jni_crate() {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>, needles: &[String]) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found, needles);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                if needles.iter().any(|n| source.contains(n)) {
                    found.push(path);
                }
            }
        }
    }
    // Put together here, so that this file does not match itself.
    let needles = ["Log", "LogContext"].map(|prefix| format!("{prefix}ErrorAndDefault"));
    let ui = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for dir in [ui.join("src"), ui.join("../../apps/zalor-android/src")] {
        walk(&dir, &mut found, &needles);
    }
    assert!(found.is_empty(), "{found:?}");
}

/// A bridge installed with the window is missing from a process the Android service started.
#[test]
fn no_bridge_is_installed_with_the_window() {
    // platform/android.rs is the activity's window: `launch_android` and what it draws.
    let window = include_str!("android.rs");
    assert!(
        !window.contains("::install("),
        "install process-wide bridges in android_bridges::install_process_bridges"
    );
    // The same for the model the bubbles, heads and chat windows draw.
    assert!(!window.contains("set_client("));
}

#[test]
fn a_notice_shows_in_the_chat_that_caused_it_and_once_in_the_main_window() {
    let (a, b) = (ConvId::new("a"), ConvId::new("b"));
    let mut notices = Notices::default();
    notices.push(None, Notice::Saved);
    notices.push(Some(a.clone()), Notice::SaveFailed);
    notices.push(Some(a.clone()), Notice::SaveFailed);
    notices.push(Some(a.clone()), Notice::NoApp);
    // Another chat's window has none of it.
    assert!(notices.of(&b).is_empty());
    assert_eq!(notices.of(&a), [Notice::SaveFailed, Notice::NoApp]);
    // The main window shows each once, and takes nothing from the chat's window.
    assert_eq!(
        notices.take_for_main(),
        [Notice::Saved, Notice::SaveFailed, Notice::NoApp]
    );
    assert!(notices.take_for_main().is_empty());
    assert_eq!(notices.of(&a), [Notice::SaveFailed, Notice::NoApp]);
    notices.dismiss(&b);
    assert_eq!(notices.of(&a).len(), 2);
    notices.dismiss(&a);
    assert!(notices.of(&a).is_empty());
    assert!(notices.take_for_main().is_empty());
    // Dismissed before the main window drew: it still shows it there.
    notices.push(Some(a.clone()), Notice::NoApp);
    notices.dismiss(&a);
    assert!(notices.of(&a).is_empty());
    assert_eq!(notices.take_for_main(), [Notice::NoApp]);
}
