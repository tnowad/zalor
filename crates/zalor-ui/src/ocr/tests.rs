//! Text in photos on screen, with a fake engine: nothing here asks the machine for one.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Context, Event, Key, Modifiers, OutputCommand, Pos2, pos2, vec2};
use zalor_model::sharing::SharingEvent;
use zalor_model::{Account, ClientEvent, ConvId, MsgId, State, UserId};
use zalor_ocr::{Cancel, Engine, Error, Info, Line, Page, Picture, Rect, Word};

use super::actions::{Action, actions};
use super::viewer;
use crate::image_viewer::{self, Origin, ViewerItem};

const URL: &str = "https://p.zdn.vn/a.png";

/// Says it saw "Xin chào / bạn", and the size it was given.
pub(crate) struct Fake {
    pub(crate) vietnamese: bool,
    pub(crate) seen: std::sync::Mutex<Vec<(u32, u32)>>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            vietnamese: true,
            seen: std::sync::Mutex::default(),
        }
    }
}

pub(crate) fn word(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.into(),
        rect: Rect {
            x,
            y,
            w: 0.2,
            h: 0.2,
        },
    }
}

impl Engine for Fake {
    fn info(&self) -> Info {
        Info {
            name: "fake",
            vietnamese: self.vietnamese,
        }
    }

    fn read(&self, p: &Picture, _: &Cancel, _: Instant) -> Result<Page, Error> {
        self.seen.lock().unwrap().push(p.grey.dimensions());
        Ok(Page {
            lines: vec![
                Line {
                    words: vec![word("Xin", 0.1, 0.1), word("chào", 0.5, 0.1)],
                },
                Line {
                    words: vec![word("bạn", 0.1, 0.6)],
                },
            ],
        })
    }
}

pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba([250; 4]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

struct Screen {
    ctx: Context,
    state: State,
    engine: Arc<Fake>,
}

impl Screen {
    fn new() -> Self {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let engine = Arc::new(Fake::default());
        super::set_engine(&ctx, Some(engine.clone()));
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "T".into(),
            phone: None,
            avatar_url: None,
        }));
        let item = ViewerItem {
            url: URL.into(),
            name: "a.png".into(),
            thumb_url: URL.into(),
            origin: Some(Origin {
                conv: ConvId::new("a"),
                uid: 1,
                msg: Some(MsgId::new("m1")),
                sender: "Alice".into(),
                time: "14:05 25/12/2026".into(),
            }),
        };
        image_viewer::open(&ctx, vec![item], 0);
        Self { ctx, state, engine }
    }

    /// One frame of the app's order: the viewer, then what the pictures asked for.
    fn frame(&mut self, mut events: Vec<Event>, modifiers: Modifiers) -> Vec<OutputCommand> {
        events.insert(0, Event::ModifiersChanged(modifiers));
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let state = &self.state;
        let mut out = self.ctx.run_ui(input, |ui| {
            image_viewer::show(ui.ctx(), state);
        });
        out.textures_delta.clear();
        for command in crate::media::after_frame(&self.ctx, &mut self.state) {
            if let zalor_model::Command::FetchMedia { url } = command {
                self.state.apply(ClientEvent::MediaLoaded {
                    url,
                    bytes: png(400, 200),
                });
            }
        }
        out.platform_output.commands
    }

    fn quiet(&mut self) {
        self.frame(Vec::new(), Modifiers::NONE);
    }

    /// Frames until `done`, for the worker threads.
    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(20), "never happened");
            self.quiet();
            std::thread::sleep(Duration::from_millis(2));
        }
        self.quiet();
    }

    fn read(&mut self) {
        // The picture first: the button reads what is shown.
        self.until(|s| crate::media::full_texture(&s.ctx, &s.state, URL).is_some());
        viewer::toggle(&self.ctx, URL, 0);
        self.until(|s| viewer::read_text(&s.ctx).is_some());
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> Vec<OutputCommand> {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        let out = self.frame(vec![event(true)], modifiers);
        self.frame(vec![event(false)], Modifiers::NONE);
        out
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(
            vec![Event::PointerMoved(from), button(from, true)],
            Modifiers::NONE,
        );
        self.frame(vec![Event::PointerMoved(to)], Modifiers::NONE);
        self.frame(vec![button(to, false)], Modifiers::NONE);
    }
}

fn copied(commands: &[OutputCommand]) -> Option<&str> {
    commands.iter().find_map(|c| match c {
        OutputCommand::CopyText(t) => Some(t.as_str()),
        _ => None,
    })
}

#[test]
fn words_are_read_chosen_and_copied() {
    let mut s = Screen::new();
    s.read();
    assert_eq!(viewer::read_text(&s.ctx).as_deref(), Some("Xin chào\nbạn"));
    // Small pictures are doubled.
    assert_eq!(*s.engine.seen.lock().unwrap(), [(800, 400)]);

    // The picture is 400 x 200 in the middle: from "Xin" to "chào".
    s.drag(pos2(520.0, 336.0), pos2(690.0, 336.0));
    let out = s.frame(vec![Event::Copy], Modifiers::COMMAND);
    assert_eq!(copied(&out), Some("Xin chào"));

    let command = Modifiers::COMMAND;
    s.key(Key::A, command);
    let out = s.frame(vec![Event::Copy], command);
    assert_eq!(copied(&out), Some("Xin chào\nbạn"));

    // Escape leaves text mode and keeps the viewer.
    s.key(Key::Escape, Modifiers::NONE);
    assert!(!viewer::is_on(&s.ctx) && image_viewer::is_open(&s.ctx));
}

#[test]
fn a_turned_picture_is_read_as_turned() {
    let mut s = Screen::new();
    s.read();
    s.key(Key::R, Modifiers::NONE);
    s.until(|s| s.engine.seen.lock().unwrap().len() == 2 && viewer::read_text(&s.ctx).is_some());
    assert_eq!(s.engine.seen.lock().unwrap()[1], (400, 800));
}

#[test]
fn block_sharing_and_the_lock_stop_it() {
    let mut s = Screen::new();
    s.read();
    s.state.apply(ClientEvent::Sharing(SharingEvent::Changed {
        conv: ConvId::new("a"),
        blocked: true,
    }));
    s.quiet();
    assert!(!viewer::is_on(&s.ctx), "block sharing stops it, as copying");

    s.state.apply(ClientEvent::Sharing(SharingEvent::Changed {
        conv: ConvId::new("a"),
        blocked: false,
    }));
    s.read();
    super::clear(&s.ctx);
    assert!(!viewer::is_on(&s.ctx));
}

#[test]
fn closing_cancels_the_work() {
    let ctx = Context::default();
    let job = super::Job::start(&ctx, Arc::new(Fake::default()), || Some(Vec::new()));
    drop(job);
    viewer::toggle(&ctx, URL, 0);
    assert!(!viewer::is_on(&ctx), "without an engine there is nothing");
}

#[test]
fn links_and_numbers_become_actions() {
    let found = actions("Xem www.example.com và gọi 0912 345 678\nSTK 19036123456789");
    let kinds: Vec<&Action> = found.iter().map(|(_, a)| a).collect();
    assert!(matches!(
        kinds[..],
        [
            Action::Open(url),
            Action::Find(phone),
            Action::Copy(number),
            Action::Copy(account),
        ] if url == "https://www.example.com" && phone == "0912345678"
            && number == phone && account == "19036123456789"
    ));
    assert!(actions("không có gì").is_empty());
}

#[test]
fn the_dialog_shows_the_text_of_several_pictures() {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    super::set_engine(&ctx, Some(Arc::new(Fake::default())));
    let picture = || image::RgbaImage::new(64, 32);
    super::dialog::open(&ctx, move || vec![picture(), picture()]);
    let start = Instant::now();
    loop {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            super::dialog::show(ui.ctx());
        });
        out.textures_delta.clear();
        let shown = format!("{:?}", out.shapes);
        if shown.contains("Xin chào") {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "never shown");
        std::thread::sleep(Duration::from_millis(2));
    }
    super::dialog::close(&ctx);
}

/// Pictures of text mode for a look by eye, with the real engine `ZALOR_TESSERACT` names:
/// `ZALOR_SNAPSHOT_DIR=... cargo test -p zalor-ui snapshot_copy_text`.
#[test]
#[allow(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    reason = "one picture of a small window, start to end"
)]
fn snapshot_copy_text() {
    use crate::ui_tests::snapshot_tests::{Canvas, Textures};
    let (Some(dir), Some(program)) = (
        std::env::var_os("ZALOR_SNAPSHOT_DIR"),
        std::env::var_os("ZALOR_TESSERACT"),
    ) else {
        return;
    };
    let engine = zalor_ocr::tesseract::Tesseract::at(program).expect("a Tesseract");
    // A picture of text, drawn by egui itself.
    let picture = {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let size = [560, 300];
        let mut textures = Textures::default();
        let mut canvas = Canvas::new(size, egui::Color32::WHITE);
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(560.0, 300.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let text = "Phiếu chuyển khoản\nNgân hàng Vietcombank\nSTK: 0071001234567\n\
                    Liên hệ 0912 345 678\nXem thêm: www.example.com\nCảm ơn bạn đã ủng hộ!";
                ui.painter().text(
                    pos2(24.0, 20.0),
                    egui::Align2::LEFT_TOP,
                    text,
                    egui::FontId::proportional(28.0),
                    egui::Color32::BLACK,
                );
            });
            textures.apply(
                out.textures_delta
                    .set
                    .iter()
                    .map(|(id, d)| (id, d.as_slice())),
            );
            out.textures_delta.clear();
            canvas = Canvas::new(size, egui::Color32::WHITE);
            canvas.draw(&ctx.tessellate(out.shapes, out.pixels_per_point), &textures);
        }
        let path = std::path::Path::new(&dir).join("picture.png");
        std::fs::create_dir_all(&dir).unwrap();
        canvas.save(&path);
        std::fs::read(path).unwrap()
    };
    for (name, size, dark, lang) in [
        ("copy-text-1280", [1280, 800], false, crate::i18n::Lang::En),
        ("copy-text-360", [360, 800], true, crate::i18n::Lang::Vi),
    ] {
        let mut s = Screen::new();
        super::set_engine(&s.ctx, Some(Arc::new(engine.clone())));
        s.ctx.set_theme(if dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        crate::i18n::set_language(lang);
        let screen = vec2(size[0] as f32, size[1] as f32);
        let mut textures = Textures::default();
        let start = Instant::now();
        let mut on = false;
        let mut settled = 0;
        while settled < 3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, screen)),
                ..Default::default()
            };
            let state = &s.state;
            let mut out = s.ctx.run_ui(input, |ui| {
                image_viewer::show(ui.ctx(), state);
            });
            textures.apply(
                out.textures_delta
                    .set
                    .iter()
                    .map(|(id, d)| (id, d.as_slice())),
            );
            out.textures_delta.clear();
            for command in crate::media::after_frame(&s.ctx, &mut s.state) {
                if let zalor_model::Command::FetchMedia { url } = command {
                    s.state.apply(ClientEvent::MediaLoaded {
                        url,
                        bytes: picture.clone(),
                    });
                }
            }
            if !on && crate::media::full_texture(&s.ctx, &s.state, URL).is_some() {
                on = true;
                viewer::toggle(&s.ctx, URL, 0);
            }
            if viewer::read_text(&s.ctx).is_some() {
                settled += 1;
            }
            if settled == 3 {
                let mut canvas = Canvas::new(size, egui::Color32::BLACK);
                canvas.draw(
                    &s.ctx.tessellate(out.shapes, out.pixels_per_point),
                    &textures,
                );
                canvas.save(&std::path::Path::new(&dir).join(format!("{name}.png")));
            }
            assert!(start.elapsed() < Duration::from_secs(60), "never read");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    crate::i18n::set_language(crate::i18n::Lang::En);
}

/// A chat whose one message is the photo at [`URL`].
fn chat_with_a_photo() -> (Screen, ConvId) {
    use zalor_model::{
        Attachment, AttachmentKind, Conversation, ConversationKind, IncomingMessage, MessageBody,
        Reactions, Timestamp,
    };
    let mut s = Screen::new();
    let conv = ConvId::new("a");
    s.state
        .apply(ClientEvent::ConversationsLoaded(vec![Conversation {
            id: conv.clone(),
            kind: ConversationKind::Direct {
                peer: UserId::new("a"),
            },
            name: "An".into(),
            avatar_url: None,
            last_message: None,
            last_activity: Timestamp(1),
            unread: 0,
            marked_unread: false,
            pin_ts: None,
            tab: zalor_model::ChatTab::default(),
            top_members: Vec::new(),
            stranger: false,
            special: zalor_model::SpecialChat::None,
            rev: 0,
        }]));
    s.state.apply(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: IncomingMessage {
            server_id: MsgId::new("5"),
            local_id: None,
            sender: UserId::new("a"),
            ts: Timestamp(1),
            body: MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Image {
                    width: 4,
                    height: 4,
                },
                name: String::new(),
                size: 0,
                url: Some(URL.into()),
                thumb_url: None,
                full_url: None,
                duration_ms: 0,
                album: None,
                folder: false,
                urgency: None,
            }),
            reactions: Reactions::default(),
        },
    });
    (s, conv)
}

#[test]
fn seen_photos_are_read_for_search_only_when_turned_on() {
    let (mut s, _) = chat_with_a_photo();
    let bytes: Arc<[u8]> = png(8, 8).into();
    let run = |s: &mut Screen| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(300) {
            drop(super::index::tick(&s.ctx, &mut s.state));
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    super::index::seen(&s.ctx, URL, &bytes);
    run(&mut s);
    assert_eq!(s.state.photo_texts().count(), 0, "off by default");

    crate::chat_prefs::set(
        &s.ctx,
        crate::chat_prefs::ChatPrefs {
            photo_search: true,
            ..Default::default()
        },
    );
    s.state.set_photo_search(true);
    super::index::seen(&s.ctx, URL, &bytes);
    let start = Instant::now();
    while s.state.photo_texts().count() == 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "never read");
        drop(super::index::tick(&s.ctx, &mut s.state));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        zalor_model::search::search(&s.state, "xin chao")
            .messages
            .len(),
        1
    );
}

/// The other photos are asked of the device only while nobody uses the app, and not when the
/// user paused it; nothing is ever fetched.
#[test]
fn older_photos_are_read_only_while_away_and_not_paused() {
    let (mut s, _) = chat_with_a_photo();
    crate::chat_prefs::set(
        &s.ctx,
        crate::chat_prefs::ChatPrefs {
            photo_search: true,
            ..Default::default()
        },
    );
    s.state.set_photo_search(true);
    // Frames at `from` seconds and on, with what the last of them asked for.
    let frames = |s: &mut Screen, from: f64, count: u32, events: Vec<Event>| {
        let mut asked = Vec::new();
        for n in 0..count {
            let input = egui::RawInput {
                time: Some(from + f64::from(n) * 0.1),
                events: events.clone(),
                ..Default::default()
            };
            let mut out = s.ctx.run_ui(input, |ui| {
                asked.extend(super::index::tick(ui.ctx(), &mut s.state));
            });
            out.textures_delta.clear();
        }
        asked
    };
    let moved = vec![Event::PointerMoved(pos2(1.0, 1.0))];
    assert!(frames(&mut s, 1.0, 5, moved.clone()).is_empty(), "in use");
    super::index::set_paused(&s.ctx, true);
    assert!(frames(&mut s, 100.0, 5, Vec::new()).is_empty(), "paused");
    super::index::set_paused(&s.ctx, false);
    let asked = frames(&mut s, 200.0, 5, Vec::new());
    assert_eq!(
        asked,
        vec![zalor_model::Command::ReadLocalPhoto {
            urls: vec![URL.to_owned()]
        }]
    );
    assert_eq!(super::index::left(&s.ctx).0, 1);
    s.state.apply(ClientEvent::LocalPhoto {
        asked: URL.to_owned(),
        found: Some((URL.to_owned(), png(8, 8))),
    });
    let start = Instant::now();
    let mut at = 300.0;
    while s.state.photo_texts().count() == 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "never read");
        frames(&mut s, at, 1, Vec::new());
        at += 0.1;
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(super::index::left(&s.ctx).0, 0);
    assert!(
        frames(&mut s, at + 700.0, 10, Vec::new()).is_empty(),
        "read"
    );
}

/// `ZALOR_SNAPSHOT_DIR=... cargo test -p zalor-ui snapshot_search_setting`: the switch on the
/// General page.
#[test]
#[allow(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    reason = "one picture of a small window, start to end"
)]
fn snapshot_search_setting() {
    use crate::ui_tests::snapshot_tests::{Canvas, Textures};
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    for (name, size, dark, lang) in [
        (
            "search-setting-1280",
            [1280, 800],
            false,
            crate::i18n::Lang::En,
        ),
        (
            "search-setting-360",
            [360, 800],
            true,
            crate::i18n::Lang::Vi,
        ),
    ] {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        super::set_engine(&ctx, Some(Arc::new(Fake::default())));
        ctx.set_theme(if dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        crate::i18n::set_language(lang);
        let mut prefs = crate::AppPrefs::default();
        let mut page = crate::settings_ui::SettingsState::default();
        let mut dialog = Some(crate::dialogs::Dialog::Settings(
            crate::dialogs::Page::General,
        ));
        let state = State::new();
        let backup = crate::backup_ui::BackupStatus::default();
        let storage = crate::StorageStatus::default();
        let desktop = crate::desktop_prefs::DesktopInfo::default();
        let video = zalor_model::VideoFeed::default();
        // The words to scroll to.
        let wanted = crate::i18n::t("ocr.search_setting");
        let screen = vec2(size[0] as f32, size[1] as f32);
        let mut textures = Textures::default();
        let mut canvas = Canvas::new(size, egui::Color32::BLACK);
        let mut found: Option<f32> = None;
        for frame in 0..60 {
            let at = pos2(screen.x * 0.7, screen.y * 0.6);
            let events = match found {
                Some(y) if y > screen.y * 0.7 || y < 120.0 => vec![
                    Event::PointerMoved(at),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, (screen.y * 0.4 - y).clamp(-300.0, 300.0)),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: Modifiers::NONE,
                    },
                ],
                None if frame > 3 => vec![
                    Event::PointerMoved(at),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -200.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: Modifiers::NONE,
                    },
                ],
                _ => Vec::new(),
            };
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, screen)),
                time: Some(f64::from(frame) * 0.1),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let mut extra = crate::dialogs::DialogContext {
                    prefs: &mut prefs,
                    backup: &backup,
                    storage: &storage,
                    page: &mut page,
                    video: &video,
                    desktop: &desktop,
                };
                crate::dialogs::show(ui.ctx(), &mut dialog, &state, &mut extra);
            });
            found = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == wanted => Some(t.pos.y),
                    _ => None,
                })
                .or(found);
            textures.apply(
                out.textures_delta
                    .set
                    .iter()
                    .map(|(id, d)| (id, d.as_slice())),
            );
            out.textures_delta.clear();
            canvas = Canvas::new(size, egui::Color32::BLACK);
            canvas.draw(&ctx.tessellate(out.shapes, out.pixels_per_point), &textures);
        }
        std::fs::create_dir_all(&dir).unwrap();
        canvas.save(&std::path::Path::new(&dir).join(format!("{name}.png")));
    }
    crate::i18n::set_language(crate::i18n::Lang::En);
}

/// The dialog has targets a finger can press.
#[test]
fn the_text_dialog_fits_a_finger() {
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::with_lang(lang, || {
            crate::responsive_tests::fits_a_finger("copy text dialog", |ui| {
                let ctx = ui.ctx().clone();
                let opened = egui::Id::unique("opened");
                if ctx.data(|d| d.get_temp::<bool>(opened)).is_none() {
                    ctx.data_mut(|d| d.insert_temp(opened, true));
                    super::set_engine(&ctx, Some(Arc::new(Fake::default())));
                    super::dialog::open(&ctx, || vec![image::RgbaImage::new(8, 8)]);
                }
                super::dialog::show(&ctx);
            });
        });
    }
}

/// Draws `screen` until it is still and saves it as `<name>-<width>.png` in
/// `ZALOR_SNAPSHOT_DIR`, dark, English at 1280x800 and Vietnamese at 360x800.
pub(crate) fn snapshot_dark(
    name: &str,
    vietnamese: bool,
    screen: impl Fn(&Context) -> Box<dyn FnMut(&mut egui::Ui)>,
) {
    use crate::ui_tests::snapshot_tests::{Canvas, Textures};
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    for (size, lang) in [
        ([1280usize, 800usize], crate::i18n::Lang::En),
        ([360, 800], crate::i18n::Lang::Vi),
    ] {
        // Held for this thread: other tests set the language of the process.
        crate::i18n::with_lang(lang, || {
            let ctx = Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            ctx.set_theme(egui::Theme::Dark);
            let engine = Fake {
                vietnamese,
                ..Default::default()
            };
            super::set_engine(&ctx, Some(Arc::new(engine)));
            let mut draw = screen(&ctx);
            let mut textures = Textures::default();
            let mut canvas = Canvas::new(size, egui::Color32::BLACK);
            #[allow(clippy::cast_precision_loss, reason = "a window's size")]
            let window = vec2(size[0] as f32, size[1] as f32);
            for frame in 0..40 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, window)),
                    time: Some(f64::from(frame) * 0.1),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| draw(ui));
                textures.apply(
                    out.textures_delta
                        .set
                        .iter()
                        .map(|(id, d)| (id, d.as_slice())),
                );
                out.textures_delta.clear();
                canvas = Canvas::new(size, egui::Color32::BLACK);
                canvas.draw(&ctx.tessellate(out.shapes, out.pixels_per_point), &textures);
                std::thread::sleep(Duration::from_millis(5));
            }
            std::fs::create_dir_all(&dir).unwrap();
            canvas.save(&std::path::Path::new(&dir).join(format!("{name}-{}.png", size[0])));
        });
    }
}

/// A made-up capture: a grey window with two darker bars.
fn made_up_capture() -> image::RgbaImage {
    image::RgbaImage::from_fn(960, 600, |x, y| {
        let bar = (80..120).contains(&y) && x < 640 || (180..210).contains(&y) && x < 420;
        image::Rgba(if bar {
            [40, 40, 40, 255]
        } else {
            [225, 228, 232, 255]
        })
    })
}

#[test]
fn snapshot_screenshot_tool() {
    snapshot_dark("screenshot-tool", true, |_| {
        let mut dialog = crate::attach::dialogs::CropDialog::new(made_up_capture());
        let mut hide = false;
        Box::new(move |ui| {
            let _ = dialog.show(ui.ctx(), &mut hide);
        })
    });
}

#[test]
fn snapshot_text_dialog() {
    snapshot_dark("text-dialog", false, |ctx| {
        super::dialog::open(ctx, || vec![made_up_capture()]);
        Box::new(|ui| super::dialog::show(ui.ctx()))
    });
}
