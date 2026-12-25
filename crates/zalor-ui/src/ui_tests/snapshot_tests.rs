//! Headless pictures of the conversation view, for comparing it with the reference
//! (docs/ui-message-view.md). egui's tessellated output is rasterised on the CPU, so no GPU or
//! window is needed.
//!
//! `snapshot_renders_both_themes` always runs (it checks that bubbles land on the log's
//! background); set `ZALOR_SNAPSHOT_DIR` to also write `conversation-light.png` and
//! `conversation-dark.png` there.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    reason = "pixel maths on small canvases"
)]

use std::collections::HashMap;

use egui::epaint::{ClippedPrimitive, ImageDelta, Primitive};
use egui::{Color32, ImageData, Pos2, Rect, TextureId, vec2};
use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, ConvId, Conversation, ConversationKind,
    IncomingMessage, MessageBody, MsgId, Profile, Reactions, ReplyQuote, RichText, State, Sticker,
    Timestamp, UserId,
};

use crate::conversation::{Chrome, ConversationView};

/// A CPU canvas: premultiplied RGBA, `size` pixels.
pub(crate) struct Canvas {
    size: [usize; 2],
    pixels: Vec<[f32; 4]>,
}

/// The textures egui uploaded (the font atlas, mostly).
#[derive(Default)]
pub(crate) struct Textures(HashMap<TextureId, egui::ColorImage>);

impl Textures {
    pub(crate) fn apply<'a>(
        &mut self,
        set: impl IntoIterator<Item = (&'a TextureId, &'a [ImageDelta])>,
    ) {
        for (id, delta) in set
            .into_iter()
            .flat_map(|(id, ds)| ds.iter().map(move |d| (*id, d)))
        {
            let ImageData::Color(image) = &delta.image;
            match delta.pos {
                None => {
                    self.0.insert(id, (**image).clone());
                }
                Some([x0, y0]) => {
                    let Some(target) = self.0.get_mut(&id) else {
                        continue;
                    };
                    for y in 0..image.size[1] {
                        for x in 0..image.size[0] {
                            let at = (y0 + y) * target.size[0] + x0 + x;
                            target.pixels[at] = image.pixels[y * image.size[0] + x];
                        }
                    }
                }
            }
        }
    }

    fn sample(&self, id: TextureId, uv: Pos2) -> [f32; 4] {
        let Some(image) = self.0.get(&id) else {
            return [1.0; 4];
        };
        let [w, h] = image.size;
        let x = (uv.x * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let y = (uv.y * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |x: usize, y: usize| {
            let c = image.pixels[y * w + x];
            [c.r(), c.g(), c.b(), c.a()].map(|v| f32::from(v) / 255.0)
        };
        let (a, b, c, d) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}

impl Canvas {
    pub(crate) fn new(size: [usize; 2], fill: Color32) -> Self {
        let c = [fill.r(), fill.g(), fill.b(), fill.a()].map(|v| f32::from(v) / 255.0);
        Self {
            size,
            pixels: vec![c; size[0] * size[1]],
        }
    }

    pub(crate) fn draw(&mut self, primitives: &[ClippedPrimitive], textures: &Textures) {
        for clipped in primitives {
            let Primitive::Mesh(mesh) = &clipped.primitive else {
                continue;
            };
            let clip = clipped.clip_rect;
            for tri in mesh.indices.as_chunks::<3>().0 {
                let v = [0, 1, 2].map(|k| mesh.vertices[tri[k] as usize]);
                self.triangle(&v, clip, mesh.texture_id, textures);
            }
        }
    }

    fn triangle(
        &mut self,
        v: &[egui::epaint::Vertex; 3],
        clip: Rect,
        texture: TextureId,
        textures: &Textures,
    ) {
        let (a, b, c) = (v[0].pos, v[1].pos, v[2].pos);
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area.abs() < 1e-6 {
            return;
        }
        let min_x = a.x.min(b.x).min(c.x).max(clip.min.x).max(0.0).floor() as usize;
        let max_x = (a.x.max(b.x).max(c.x).min(clip.max.x).ceil() as usize).min(self.size[0]);
        let min_y = a.y.min(b.y).min(c.y).max(clip.min.y).max(0.0).floor() as usize;
        let max_y = (a.y.max(b.y).max(c.y).min(clip.max.y).ceil() as usize).min(self.size[1]);
        for y in min_y..max_y {
            for x in min_x..max_x {
                let p = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((b.x - p.x) * (c.y - p.y) - (b.y - p.y) * (c.x - p.x)) / area;
                let w1 = ((c.x - p.x) * (a.y - p.y) - (c.y - p.y) * (a.x - p.x)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let uv = Pos2::new(
                    w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x,
                    w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y,
                );
                let tex = textures.sample(texture, uv);
                let color: [f32; 4] = std::array::from_fn(|i| {
                    let channel =
                        |vert: &egui::epaint::Vertex| f32::from(vert.color.to_array()[i]) / 255.0;
                    w0 * channel(&v[0]) + w1 * channel(&v[1]) + w2 * channel(&v[2])
                });
                let src: [f32; 4] = std::array::from_fn(|i| color[i] * tex[i]);
                let dst = &mut self.pixels[y * self.size[0] + x];
                for i in 0..4 {
                    dst[i] = src[i] + dst[i] * (1.0 - src[3]);
                }
            }
        }
    }

    fn pixel(&self, x: usize, y: usize) -> Color32 {
        let p = self.pixels[y * self.size[0] + x];
        let a = p[3].max(1e-6);
        let c = |v: f32| ((v / a).clamp(0.0, 1.0) * 255.0).round() as u8;
        Color32::from_rgb(c(p[0]), c(p[1]), c(p[2]))
    }

    pub(crate) fn save(&self, path: &std::path::Path) {
        let mut img = image::RgbImage::new(self.size[0] as u32, self.size[1] as u32);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let c = self.pixel(x as usize, y as usize);
            *px = image::Rgb([c.r(), c.g(), c.b()]);
        }
        img.save(path).expect("write the snapshot");
    }
}

fn me() -> UserId {
    UserId::new("me")
}

/// A group chat shaped like the reference screenshots: runs from two other members and from the
/// account, a day separator, a long-pause separator, an image, a sticker, a file, a quote and
/// reactions. All names and texts are made up.
#[expect(clippy::too_many_lines, reason = "one literal per sample message")]
pub(super) fn sample_state() -> (State, ConvId) {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: me(),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let conv = ConvId::new("g1");
    state.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv.clone(),
        ConversationKind::Group { member_count: 12 },
        "Weekend hiking club",
    )]));
    state.apply(ClientEvent::ProfilesLoaded(vec![
        Profile {
            user_id: UserId::new("lan"),
            display_name: "Lan Pham".into(),
            avatar_url: None,
        },
        Profile {
            user_id: UserId::new("an"),
            display_name: "An Tran".into(),
            avatar_url: None,
        },
    ]));
    // Two days ago at 08:00 local time.
    let day = chrono::Local::now().date_naive() - chrono::Days::new(2);
    let base = day
        .and_hms_opt(8, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap()
        .timestamp_millis();
    let mut n = 0;
    let mut msg = |sender: &str, minutes: i64, body: MessageBody| {
        n += 1;
        IncomingMessage {
            server_id: MsgId::new(format!("s{n}")),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(base + minutes * 60_000),
            body,
            reactions: Reactions::default(),
        }
    };
    let text = |t: &str| MessageBody::Text(t.into());
    let mut liked = msg(
        "lan",
        1,
        text(
            "Here is the plan for Saturday:\n1. Meet at the gate at 6:30\n2. Bring water and a jacket",
        ),
    );
    liked.reactions.add("👍", &UserId::new("an"), 1);
    liked.reactions.add("❤", &me(), 1);
    let messages = vec![
        msg("lan", 0, text("Good morning everyone!")),
        liked,
        msg("an", 3, text("Sounds good, count me in")),
        msg(
            "an",
            4,
            MessageBody::Sticker(Sticker {
                id: 1,
                category: 1,
                url: None,
            }),
        ),
        msg("me", 6, text("I'll bring the first-aid kit")),
        msg(
            "me",
            7,
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::File,
                name: "trail_map_2026.pdf".into(),
                size: 2_300_000,
                url: Some("https://cdn.test/map.pdf".into()),
                ..Attachment::default()
            }),
        ),
        msg(
            "lan",
            75,
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Image {
                    width: 1200,
                    height: 800,
                },
                url: Some("https://cdn.test/view.jpg".into()),
                ..Attachment::default()
            }),
        ),
        msg(
            "lan",
            76,
            MessageBody::RichText(RichText {
                quick_replies: Vec::new(),
                text: "Is this the right parking lot?".into(),
                styles: Vec::new(),
                mentions: Vec::new(),
                quote: Some(ReplyQuote {
                    sender: Some(me()),
                    msg: None,
                    text: "I'll bring the first-aid kit".into(),
                    thumb_url: None,
                }),
                urgency: None,
            }),
        ),
        msg("me", 78, text("Yes, the one next to the visitor centre")),
    ];
    state.apply(ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages,
        has_older: false,
    });
    (state, conv)
}

/// Renders the conversation view `size` points large at 1 pixel per point.
fn render(theme: egui::Theme, size: [usize; 2], pointer: Option<Pos2>) -> Canvas {
    render_with(sample_state(), theme, size, pointer, |_| {})
}

/// [`render`] of `state`, after `setup` handed the context what the app would.
pub(super) fn render_with(
    (state, conv): (State, ConvId),
    theme: egui::Theme,
    size: [usize; 2],
    pointer: Option<Pos2>,
    setup: impl FnOnce(&egui::Context),
) -> Canvas {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    ctx.set_theme(theme);
    setup(&ctx);
    let mut view = ConversationView::default();
    let mut textures = Textures::default();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(size[0] as f32, size[1] as f32));
    let mut last = None;
    // A few frames: fonts load, rows get measured, the view settles at the bottom.
    for _ in 0..6 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            view.show(ui, &state, &conv, Chrome::default());
        });
        textures.apply(
            out.textures_delta
                .set
                .iter()
                .map(|(id, ds)| (id, ds.as_slice())),
        );
        out.textures_delta.clear();
        last = Some((out.shapes, out.pixels_per_point));
    }
    let (shapes, ppp) = last.expect("a frame");
    let primitives = ctx.tessellate(shapes, ppp);
    let mut canvas = Canvas::new(
        size,
        crate::theme::palette_of(theme == egui::Theme::Dark).surface,
    );
    canvas.draw(&primitives, &textures);
    canvas
}

/// The window sizes new screens are looked at in.
pub(crate) const LOOK_SIZES: [(f32, f32); 5] = [
    (320.0, 568.0),
    (360.0, 800.0),
    (800.0, 360.0),
    (768.0, 1024.0),
    (1280.0, 800.0),
];

/// With `ZALOR_SNAPSHOT_DIR` set, saves `screen` at every [`LOOK_SIZES`], light and dark, in
/// both languages, as `<name>-<width>x<height>-<theme>-<language>.png`; the small sizes in
/// touch mode. `events` are fed on the given frames. Run alone: the language is the process's.
pub(crate) fn look_at(
    name: &str,
    events: &dyn Fn(usize, (f32, f32)) -> Vec<egui::Event>,
    screen: &mut dyn FnMut(&mut egui::Ui),
) {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    for (lang, code) in [(crate::i18n::Lang::En, "en"), (crate::i18n::Lang::Vi, "vi")] {
        crate::i18n::set_language(lang);
        for (w, h) in LOOK_SIZES {
            for (theme, shade) in [(egui::Theme::Light, "light"), (egui::Theme::Dark, "dark")] {
                let ctx = egui::Context::default();
                crate::fonts::install(&ctx);
                crate::theme::apply(&ctx);
                ctx.set_theme(theme);
                let mode = if w < 1000.0 {
                    crate::input_mode::InputMode::Touch
                } else {
                    crate::input_mode::InputMode::Mouse
                };
                crate::input_mode::set(&ctx, mode);
                let mut textures = Textures::default();
                let window = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
                let mut last = None;
                for frame in 0..10 {
                    let raw = egui::RawInput {
                        screen_rect: Some(window),
                        time: Some(frame as f64 / 10.0),
                        events: events(frame, (w, h)),
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(raw, |ui| {
                        let fill = crate::theme::palette(ui).surface;
                        ui.painter().rect_filled(window, 0.0, fill);
                        screen(ui);
                    });
                    textures.apply(
                        out.textures_delta
                            .set
                            .iter()
                            .map(|(id, ds)| (id, ds.as_slice())),
                    );
                    out.textures_delta.clear();
                    last = Some((out.shapes, out.pixels_per_point));
                }
                let (shapes, ppp) = last.expect("a frame");
                let primitives = ctx.tessellate(shapes, ppp);
                let fill = crate::theme::palette_of(theme == egui::Theme::Dark).surface;
                let mut canvas = Canvas::new([w as usize, h as usize], fill);
                canvas.draw(&primitives, &textures);
                let png = format!("{name}-{}x{}-{shade}-{code}.png", w as u32, h as u32);
                canvas.save(&std::path::Path::new(&dir).join(png));
            }
        }
    }
    crate::i18n::set_language(crate::i18n::Lang::En);
}

#[test]
fn snapshot_renders_both_themes() {
    for (theme, name) in [
        (egui::Theme::Light, "conversation-light.png"),
        (egui::Theme::Dark, "conversation-dark.png"),
    ] {
        let canvas = render(theme, [1157, 1300], None);
        let p = crate::theme::palette_of(theme == egui::Theme::Dark);
        // The log's background shows between the bubbles (left of where the time pills are).
        let bg = canvas.pixel(canvas.size[0] * 2 / 5, canvas.size[1] / 2);
        let distinct = |a: Color32, b: Color32| {
            (i16::from(a.r()) - i16::from(b.r())).abs()
                + (i16::from(a.g()) - i16::from(b.g())).abs()
                + (i16::from(a.b()) - i16::from(b.b())).abs()
        };
        assert!(
            distinct(bg, p.chat_bg) < 12
                || distinct(bg, p.bubble_other) < 12
                || distinct(bg, p.bubble_own) < 12,
            "{bg:?}"
        );
        if let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") {
            canvas.save(&std::path::Path::new(&dir).join(name));
            // A hovered bubble shows its react button and round menu buttons.
            render(theme, [1157, 1300], Some(Pos2::new(170.0, 230.0)))
                .save(&std::path::Path::new(&dir).join(format!("hover-{name}")));
        }
    }
}

// --- The whole shell at the reference's size ---------------------------------------------------
//
// `snapshot_full_shell` renders the screens of docs/ui-reference.md (login, main shell, group with
// the info panel, cloud notes with files, account modal, settings modal, contacts) at 1916x931,
// light theme, through the real `UiApp`. It does nothing unless `ZALOR_SNAPSHOT_DIR` is set:
//
//     ZALOR_SNAPSHOT_DIR=/tmp/zalor-ui-match/before \
//         cargo test -p zalor-ui --release snapshot_full_shell -- --nocapture
//
// All names and texts are made up; nothing comes from the reference screenshots.

mod looks;
mod places;
mod shell;

/// The screens added to the reference after the first eight: the message menu and hover, the
/// emoji and sticker panels, the name card and add-members pickers, the member list, group
/// settings, the info panel's end, the poll card, the image viewer, the storage view and a direct
/// chat. Same variables as `snapshot_full_shell`:
///
///     ZALOR_SNAPSHOT_DIR=/tmp/zalor-ui-match/r2-before \
///         cargo test -p zalor-ui snapshot_new_screens
#[test]
fn snapshot_new_screens() {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).expect("create the snapshot folder");
    for (name, shell) in [
        ("rich", shell::rich as fn() -> shell::Shell),
        ("polls", shell::polls),
        ("poll-card", shell::poll_card),
        ("poll-details", shell::poll_details),
        ("poll-panel", shell::poll_panel),
        ("poll-create", shell::poll_create),
        ("poll-create-advanced", shell::poll_create_advanced),
        ("poll-create-filled", shell::poll_create_filled),
        ("poll-card-vi", shell::poll_card_vi),
        ("poll-create-advanced-vi", shell::poll_create_advanced_vi),
        ("msgmenu", shell::message_menu),
        ("msghover", shell::message_hover),
        ("emoji", shell::emoji),
        ("emoji-recent", shell::emoji_recent),
        ("emoji-inline", shell::emoji_inline),
        ("stickers", shell::stickers),
        ("stickers-filled", shell::stickers_filled),
        ("namecard", shell::name_card),
        ("addmembers", shell::add_members),
        ("members", shell::members),
        ("managegroup", shell::manage_group),
        ("panelbottom", shell::panel_bottom),
        ("viewer", shell::viewer),
        ("storage", shell::storage),
        ("direct", shell::direct),
    ] {
        // `ZALOR_SNAPSHOT_ONLY=viewer,emoji` renders just those scenes.
        if let Ok(only) = std::env::var("ZALOR_SNAPSHOT_ONLY")
            && !only.split(',').any(|n| n == name)
        {
            continue;
        }
        shell().canvas().save(&dir.join(format!("{name}.png")));
    }
}

/// Where a click or a dialog copies text of an encrypted chat into something Zalo keeps
/// unencrypted, it is said: in a line of the dialog, or asked first.
#[test]
fn copying_out_of_an_encrypted_chat_is_said() {
    let pin = format!("{} {}", crate::icons::PUSH_PIN, crate::i18n::t("msg.pin"));
    let forward = format!(
        "{} {}",
        crate::log_extras::icons::ARROW_BEND_UP_RIGHT,
        crate::i18n::t("chat.forward")
    );
    for (name, item, line) in [
        ("task", crate::i18n::t("todo.assign"), "e2ee.copy_task"),
        (
            "reminder",
            crate::i18n::t("tools.create_reminder"),
            "e2ee.copy_reminder",
        ),
        ("pin", pin.as_str(), "e2ee.copy_pin"),
        ("forward", forward.as_str(), "e2ee.copy_forward"),
    ] {
        let mut shell = shell::trust_key([1200, 900]);
        shell.frames(4);
        let message = shell.text_at("The tickets are booked").expect(name);
        shell.right_click_at(message);
        shell.click_text(item);
        shell.frames(20);
        if name == "forward" {
            // Said once a chat without encryption is picked.
            let row = shell.rightmost_text("Dang Quan").expect("a row");
            shell.click_at(row);
            shell.frames(10);
            shell.click_text(crate::i18n::t("chat.forward"));
            shell.frames(10);
        }
        if let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") {
            let file = std::path::Path::new(&dir).join(format!("e2ee-copy-{name}.png"));
            shell.canvas().save(&file);
        }
        assert!(shell.text_at(crate::i18n::t(line)).is_some(), "{name}");
    }
}

/// Nothing leaves an encrypted chat before the person agrees, and Cancel sends nothing.
#[test]
fn leaving_encryption_waits_for_a_yes() {
    let forward = format!(
        "{} {}",
        crate::log_extras::icons::ARROW_BEND_UP_RIGHT,
        crate::i18n::t("chat.forward")
    );
    let pin = format!("{} {}", crate::icons::PUSH_PIN, crate::i18n::t("msg.pin"));
    let cloud = crate::i18n::t("msg.save_to_my_docs").to_owned();
    for (item, confirm) in [
        (forward.as_str(), "chat.forward"),
        (pin.as_str(), "msg.pin"),
        (cloud.as_str(), "common.save"),
    ] {
        for agree in [false, true] {
            let surface = if item == cloud { "cloud" } else { "" };
            let mut shell = shell::encrypted_hint(false, [1200, 900]);
            shell.frames(4);
            shell.commands();
            let message = shell.text_at("The tickets are booked").expect(surface);
            shell.right_click_at(message);
            shell.click_text(item);
            shell.frames(10);
            if confirm == "chat.forward" {
                let row = shell.rightmost_text("Dang Quan").expect("a row");
                shell.click_at(row);
                shell.frames(10);
                shell.click_text(crate::i18n::t("chat.forward"));
                shell.frames(10);
            }
            let sent = |c: &zalor_model::Command| {
                matches!(
                    c,
                    zalor_model::Command::Forward { .. } | zalor_model::Command::Pin { .. }
                )
            };
            assert!(!shell.commands().iter().any(sent), "{item}: asked first");
            assert!(shell.text_at(crate::i18n::t("e2ee.leave_title")).is_some());
            let button = if agree { confirm } else { "common.cancel" };
            shell.click_text(crate::i18n::t(button));
            shell.frames(10);
            let count = shell.commands().iter().filter(|c| sent(c)).count();
            assert_eq!(count, usize::from(agree), "{item} {agree}");
            assert!(shell.text_at(crate::i18n::t("e2ee.leave_title")).is_none());
        }
    }
}

/// Several picked messages are asked about once, and Cancel sends none of them.
#[test]
fn several_messages_leaving_encryption_are_asked_about_once() {
    for agree in [false, true] {
        let mut shell = shell::encrypted_hint(false, [1200, 900]);
        shell.frames(4);
        let conv = zalor_model::ConvId::new("g:0");
        let first = {
            let core = shell.model.lock();
            let window = core.state().messages(&conv).expect("the chat");
            window.iter().next().expect("a message").ts
        };
        shell
            .model
            .lock()
            .apply(zalor_model::ClientEvent::MessageReceived {
                conv,
                message: zalor_model::IncomingMessage {
                    server_id: zalor_model::MsgId::new("second"),
                    local_id: None,
                    sender: zalor_model::UserId::new("f0"),
                    ts: zalor_model::Timestamp(first.0 + 60_000),
                    body: zalor_model::MessageBody::Text("Bring a raincoat".into()),
                    reactions: zalor_model::Reactions::default(),
                },
            });
        shell.frames(4);
        shell.commands();
        let message = shell.text_at("The tickets are booked").expect("the first");
        shell.right_click_at(message);
        shell.click_text(crate::i18n::t("msg.select"));
        shell.frames(6);
        let second = shell
            .rightmost_text("Bring a raincoat")
            .expect("the second");
        shell.click_at(second);
        shell.frames(6);
        shell.click_text(crate::i18n::t("recall.share"));
        shell.frames(10);
        let row = shell.rightmost_text("Dang Quan").expect("a row");
        shell.click_at(row);
        shell.frames(10);
        shell.click_text(crate::i18n::t("chat.forward"));
        shell.frames(10);
        let sent = |c: &zalor_model::Command| {
            matches!(
                c,
                zalor_model::Command::Forward { .. } | zalor_model::Command::ForwardMany { .. }
            )
        };
        assert!(!shell.commands().iter().any(sent), "asked first");
        let title = crate::i18n::t("e2ee.leave_title");
        assert!(shell.text_at(title).is_some());
        assert_eq!(shell.text_at(title), shell.rightmost_text(title), "once");
        shell.click_text(crate::i18n::t(if agree {
            "chat.forward"
        } else {
            "common.cancel"
        }));
        shell.frames(10);
        let sent: Vec<_> = shell.commands().into_iter().filter(sent).collect();
        assert_eq!(shell.text_at(title), None, "not asked again");
        match sent.as_slice() {
            [] => assert!(!agree),
            [zalor_model::Command::ForwardMany { msgs, .. }] => {
                assert!(agree);
                assert_eq!(msgs.len(), 2);
            }
            other => panic!("{} commands", other.len()),
        }
    }
}

/// The notice's button says what was closed: agreeing to send without encryption only when
/// the notice said it was off.
#[test]
fn the_security_notice_buttons_close_it() {
    for (conv, label, make) in [
        (
            "u:1",
            "e2ee.off_confirm",
            shell::trust_off as fn([usize; 2]) -> shell::Shell,
        ),
        ("g:0", "e2ee.dismiss", shell::trust_key),
    ] {
        let mut shell = make([1200, 900]);
        shell.frames(4);
        shell.commands();
        assert!(shell.security_notice(conv).is_some());
        shell.click_text(crate::i18n::t(label));
        shell.frames(4);
        let closed: Vec<bool> = shell
            .commands()
            .into_iter()
            .filter_map(|c| match c {
                zalor_model::Command::AcknowledgeSecurity { conv: id, off }
                    if id.as_str() == conv =>
                {
                    Some(off)
                }
                _ => None,
            })
            .collect();
        assert_eq!(closed, [label == "e2ee.off_confirm"]);
        assert!(shell.security_notice(conv).is_none());
    }
}

/// One test per screen, so that they run side by side: each draws five sizes in every language.
macro_rules! hints_shown_whole {
    ($($surface:ident),+) => {
        mod the_encryption_notices_and_hints_are_shown_whole {
            $(
                #[test]
                fn $surface() {
                    super::hint_is_shown_whole(stringify!($surface));
                }
            )+
        }
    };
}

hints_shown_whole!(off, key, report, cloud, task, reminder, pin, forward);

/// Every new notice and hint of encrypted chats, at each tested size, in both languages: it is
/// painted whole and inside the window. With `ZALOR_SNAPSHOT_DIR` set, each is saved in both
/// themes.
fn hint_is_shown_whole(surface: &str) {
    let dir = std::env::var_os("ZALOR_SNAPSHOT_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).expect("create the snapshot folder");
    }
    let sizes = [[320, 568], [360, 800], [800, 360], [768, 1024], [1280, 800]];
    let mut failed = Vec::new();
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::with_lang(lang, || {
            for size in sizes {
                let mut shell = hint_surface(surface, size);
                let t = crate::i18n::t;
                let wanted: &[&str] = match surface {
                    "off" => &["e2ee.off", "e2ee.off_explain", "e2ee.off_confirm"],
                    "key" => &["e2ee.key_explain", "e2ee.dismiss"],
                    "report" => &["e2ee.copy_report"],
                    "cloud" => &["e2ee.copy_cloud"],
                    "task" => &["e2ee.copy_task"],
                    "reminder" => &["e2ee.copy_reminder"],
                    "pin" => &["e2ee.copy_pin"],
                    _ => &["e2ee.copy_forward"],
                };
                let name = format!("{surface}-{}x{}-{}", size[0], size[1], lang.code());
                for dark in [false, true] {
                    shell.set_dark(dark);
                    if let Some(dir) = &dir {
                        let theme = if dark { "dark" } else { "light" };
                        shell
                            .canvas()
                            .save(&dir.join(format!("{name}-{theme}.png")));
                    }
                }
                for key in wanted {
                    if shell.whole_text(t(key)) != Some(true) {
                        failed.push(format!("{name}: {key} {:?}", shell.whole_text(t(key))));
                    }
                }
            }
        });
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The screen that shows `surface`'s notice.
fn hint_surface(surface: &str, size: [usize; 2]) -> shell::Shell {
    let t = crate::i18n::t;
    let (mut shell, row) = match surface {
        "off" => (shell::trust_off(size), "Dang Quan"),
        "key" => (shell::trust_key(size), "Weekend hiking club"),
        // Only a person can be reported.
        "report" => (shell::encrypted_hint(true, size), "Dang Quan"),
        _ => (shell::encrypted_hint(false, size), "Weekend hiking club"),
    };
    shell.frames(4);
    // A narrow window starts on the chat list.
    if size[0] < 700 {
        shell.click_text(row);
        shell.frames(6);
    }
    let item = match surface {
        "report" => t("msg.report").to_owned(),
        "cloud" => t("msg.save_to_my_docs").to_owned(),
        "task" => t("todo.assign").to_owned(),
        "reminder" => t("tools.create_reminder").to_owned(),
        "pin" => format!("{} {}", crate::icons::PUSH_PIN, t("msg.pin")),
        "forward" => format!(
            "{} {}",
            crate::log_extras::icons::ARROW_BEND_UP_RIGHT,
            t("chat.forward")
        ),
        _ => return shell,
    };
    // The bubble, not the chat list's preview, which shows the same words or not by the time
    // of day the test runs.
    let message = shell
        .rightmost_text("The tickets are booked")
        .expect("a message");
    shell.right_click_at(message);
    assert!(
        shell.text_at(&item).is_some(),
        "{surface} {size:?}: no {item}"
    );
    shell.click_text(&item);
    shell.frames(20);
    if surface == "forward" {
        let row = shell.rightmost_text("Dang Quan").expect("a row");
        shell.click_at(row);
        shell.frames(10);
        shell.click_text(t("chat.forward"));
        shell.frames(10);
    }
    shell
}

/// The notice's button is as big as a finger wants, and in view, at every size.
#[test]
fn the_security_notice_fits_a_finger() {
    for make in [
        shell::trust_off as fn([usize; 2]) -> shell::Shell,
        shell::trust_key,
    ] {
        let shell = make([1280, 800]);
        for conv in ["u:1", "g:0"] {
            if shell.security_notice(conv).is_none() {
                continue;
            }
            let state = shell.model.lock().state().clone();
            let conv = zalor_model::ConvId::new(conv);
            for lang in crate::i18n::Lang::ALL {
                crate::i18n::with_lang(lang, || {
                    crate::responsive_tests::fits_a_finger("security notice", |ui| {
                        crate::e2ee::notice(ui, &state, &conv);
                    });
                });
            }
        }
    }
}

/// The five window sizes of the project.
const WINDOWS: [[usize; 2]; 5] = [[320, 568], [360, 800], [800, 360], [768, 1024], [1280, 800]];

/// Every state of setting a computer up for encrypted chats: (name, view, keys, step, online,
/// a text that has to be painted).
#[allow(clippy::type_complexity, clippy::too_many_lines, reason = "a table")]
fn setup_states() -> Vec<(
    &'static str,
    shell::SetupView,
    zalor_model::e2ee::SetupKeys,
    zalor_model::e2ee::SetupStep,
    bool,
    &'static str,
)> {
    use shell::SetupView::{Card, Dialog, Notice};
    use zalor_model::e2ee::{SetupKeys as K, SetupProblem as P, SetupStep as S};
    let registered = K::Registered {
        since: Some(zalor_model::Timestamp(1_790_000_000_000)),
        devices: vec![0, 1],
    };
    let failed = |p| S::Failed(p);
    let soon = P::TooSoon(zalor_model::Timestamp(1_790_000_000_000));
    vec![
        (
            "notice_new",
            Notice,
            K::None,
            S::Idle,
            true,
            "e2ee.setup_button",
        ),
        (
            "notice_replaced",
            Notice,
            K::Replaced,
            S::Idle,
            true,
            "e2ee.setup_again",
        ),
        (
            "confirm",
            Dialog,
            K::None,
            S::Idle,
            true,
            "e2ee.setup_confirm",
        ),
        (
            "offline",
            Dialog,
            K::None,
            S::Idle,
            false,
            "e2ee.setup_connect_first",
        ),
        (
            "refused",
            Dialog,
            K::Replaced,
            failed(P::Refused(-5)),
            true,
            "e2ee.setup_confirm",
        ),
        (
            "no_answer",
            Dialog,
            K::None,
            failed(P::NoAnswer),
            true,
            "e2ee.setup_confirm",
        ),
        (
            "storage",
            Dialog,
            K::None,
            failed(P::Storage),
            true,
            "e2ee.setup_confirm",
        ),
        (
            "too_soon",
            Dialog,
            K::None,
            failed(soon),
            true,
            "e2ee.setup_confirm",
        ),
        ("locked", Dialog, K::Locked, S::Idle, true, "common.close"),
        ("sending", Dialog, K::None, S::Sending, true, "common.close"),
        (
            "asking",
            Dialog,
            registered.clone(),
            S::AskingPhone,
            true,
            "common.close",
        ),
        (
            "waiting",
            Dialog,
            registered.clone(),
            S::WaitingForPhone,
            true,
            "e2ee.setup_ask_again",
        ),
        (
            "phone",
            Dialog,
            registered.clone(),
            failed(P::Phone),
            true,
            "e2ee.setup_ask_again",
        ),
        (
            "done",
            Dialog,
            registered.clone(),
            S::Done,
            true,
            "common.close",
        ),
        (
            "card_new",
            Card,
            K::None,
            S::Idle,
            true,
            "e2ee.setup_button",
        ),
        (
            "card_replaced",
            Card,
            K::Replaced,
            S::Idle,
            true,
            "e2ee.setup_again",
        ),
        (
            "card_waiting",
            Card,
            registered.clone(),
            S::WaitingForPhone,
            true,
            "e2ee.setup_progress",
        ),
        (
            "card_set",
            Card,
            registered,
            S::Idle,
            true,
            "e2ee.setup_card",
        ),
    ]
}

/// Each state shows what it is for at every size and in both languages. With
/// `ZALOR_SNAPSHOT_DIR` set, one sheet of all states per size, language and theme is saved.
#[test]
fn e2ee_setup_states_show_at_every_size() {
    let dir = std::env::var_os("ZALOR_SNAPSHOT_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).expect("create the snapshot folder");
    }
    // Each state is a whole window of its own, so the sizes and languages are looked at side
    // by side.
    let failed: Vec<String> = std::thread::scope(|scope| {
        let looked: Vec<_> = crate::i18n::Lang::ALL
            .into_iter()
            .flat_map(|lang| WINDOWS.map(|size| (lang, size)))
            .map(|(lang, size)| {
                let dir = dir.as_deref();
                scope.spawn(move || {
                    crate::i18n::with_lang(lang, || setup_states_at(lang, size, dir))
                })
            })
            .collect();
        looked
            .into_iter()
            .flat_map(|t| t.join().expect("a window drew"))
            .collect()
    });
    assert!(failed.is_empty(), "{failed:#?}");
}

/// What is missing at one size in one language; saves its sheets into `dir`.
fn setup_states_at(
    lang: crate::i18n::Lang,
    size: [usize; 2],
    dir: Option<&std::path::Path>,
) -> Vec<String> {
    let mut failed = Vec::new();
    let mut sheets = [false, true].map(|_| Vec::new());
    for (name, view, keys, step, online, shows) in setup_states() {
        let setup = zalor_model::e2ee::E2eeSetup { keys, step };
        // The settings' categories take the whole of a small window first.
        let mut shell = shell::e2ee_setup(setup, online, view, size);
        let want = crate::i18n::t(shows);
        // The end of the page's card may be below the fold of a small window.
        for _ in 0..4 {
            if view != shell::SetupView::Card || shell.text_at(want).is_some() {
                break;
            }
            shell.scroll_down(120.0);
        }
        if shell.text_at(want).is_none() {
            failed.push(format!("{name} {size:?} {lang:?}: no {want:?}"));
        }
        if dir.is_some() {
            for (sheet, dark) in sheets.iter_mut().zip([false, true]) {
                shell.set_dark(dark);
                sheet.push(shell.canvas());
            }
        }
    }
    if let Some(dir) = dir {
        for (sheet, theme) in sheets.iter().zip(["light", "dark"]) {
            let name = format!("setup_{}x{}_{lang:?}_{theme}.png", size[0], size[1]);
            save_sheet(sheet, size, &dir.join(name));
        }
    }
    failed
}

/// The pictures side by side, six in a row.
fn save_sheet(pictures: &[Canvas], size: [usize; 2], path: &std::path::Path) {
    const COLUMNS: usize = 6;
    const GAP: usize = 8;
    let rows = pictures.len().div_ceil(COLUMNS);
    let mut sheet = image::RgbImage::from_pixel(
        (COLUMNS * (size[0] + GAP)) as u32,
        (rows * (size[1] + GAP)) as u32,
        image::Rgb([255, 0, 255]),
    );
    for (i, picture) in pictures.iter().enumerate() {
        let (left, top) = (i % COLUMNS * (size[0] + GAP), i / COLUMNS * (size[1] + GAP));
        for y in 0..size[1] {
            for x in 0..size[0] {
                let c = picture.pixel(x, y);
                let px = image::Rgb([c.r(), c.g(), c.b()]);
                sheet.put_pixel((left + x) as u32, (top + y) as u32, px);
            }
        }
    }
    sheet.save(path).expect("write the sheet");
}

#[test]
fn snapshot_full_shell() {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).expect("create the snapshot folder");
    for (name, shell) in [
        ("login", shell::login as fn() -> shell::Shell),
        ("main", shell::empty),
        ("group", shell::group),
        ("cloud", shell::cloud),
        ("account", shell::account),
        ("settings", shell::settings),
        ("contacts", shell::contacts),
    ] {
        shell().canvas().save(&dir.join(format!("{name}.png")));
    }
}

/// The three reference screens: picture-1 (group conversation and its info panel), picture-2
/// (nothing open, the welcome carousel) and picture-3 (a new group with join notices):
///
///     ZALOR_SNAPSHOT_DIR=/tmp/zalor-match/out cargo test -p zalor-ui --release snapshot_reference
#[test]
fn snapshot_reference() {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).expect("create the snapshot folder");
    for (name, shell) in [
        ("picture-1", shell::ref_one as fn() -> shell::Shell),
        ("picture-2", shell::ref_two),
        ("picture-3", shell::ref_three),
    ] {
        shell().canvas().save(&dir.join(format!("{name}.png")));
    }
}

/// What is typed stays on this computer until it is sent, in an encrypted chat and in one
/// that is not known to be encrypted or not. The chat that is known not to be shows that the
/// typing below does look things up.
#[test]
fn typing_in_an_encrypted_chat_asks_nothing_with_the_text() {
    use zalor_model::{ClientEvent, Command, ConvId};
    for (chat, listed, encrypted) in [
        ("encrypted", true, true),
        ("not known", false, false),
        ("plain", true, false),
    ] {
        let mut shell = shell::encrypted_hint(false, [1200, 900]);
        let conv = ConvId::new("g:0");
        {
            let mut core = shell.model.lock();
            if !encrypted {
                core.apply(ClientEvent::E2eeStatus {
                    conv: conv.clone(),
                    status: None,
                });
            }
            core.apply(ClientEvent::E2eeListed {
                peers: listed,
                groups: listed,
            });
            core.apply(ClientEvent::SuggestKeywordsLoaded {
                keywords: vec!["haha".into()],
                max_words: 3,
            });
            assert_eq!(core.state().e2ee(&conv).is_some(), encrypted);
        }
        shell.frames(4);
        shell.click_text("@, Message Weekend hiking club");
        shell.frames(2);
        shell.commands();
        for typed in ["haha", " https://example.com/s3cret-plan ", "@gif"] {
            shell.frame(vec![egui::Event::Text(typed.into())]);
            shell.frames(20);
        }
        let commands = shell.commands();
        let asked = |c: &Command| {
            // None of these carries the text, or all of them stay on this computer.
            !matches!(
                c,
                Command::SendTyping { .. }
                    | Command::LoadSuggestKeywords
                    | Command::LoadStickerPacks
                    | Command::LoadQuickMessages
                    | Command::LoadGroupMembers { .. }
                    | Command::MarkRead { .. }
                    | Command::LoadPins { .. }
                    | Command::FetchMedia { .. }
                    | Command::LoadLastOnline { .. }
                    | Command::GroupTools(_)
                    | Command::Vanish(_)
            )
        };
        let asked: Vec<&Command> = commands.iter().filter(|c| asked(c)).collect();
        let link = |c: &&Command| matches!(c, Command::Link(_));
        let sticker = |c: &&Command| matches!(c, Command::SuggestStickers { .. });
        if chat == "plain" {
            assert!(
                asked.iter().any(link),
                "the link is looked up: {commands:?}"
            );
            assert!(
                asked.iter().any(sticker),
                "stickers are asked: {commands:?}"
            );
        } else {
            assert!(asked.is_empty(), "{chat}: {asked:?}");
        }
        assert!(
            shell
                .text_at("haha https://example.com/s3cret-plan @gif")
                .is_some(),
            "{chat}: the text is in the box"
        );
    }
}

/// The same of the sticker panel's and the GIF panel's search boxes and of `@gif` and
/// `@sticker`: in a chat that may be encrypted nothing typed goes to Zalo before Enter.
#[test]
fn searching_for_stickers_and_gifs_in_an_encrypted_chat_waits_for_enter() {
    use zalor_model::{ClientEvent, Command, ConvId};
    let search = |c: &Command| {
        matches!(
            c,
            Command::SearchStickers { .. }
                | Command::Gif(zalor_model::GifCommand::Feed {
                    keyword: Some(_),
                    ..
                })
        )
    };
    for (surface, chat) in ["sticker", "gif", "@gif", "@sticker"]
        .into_iter()
        .flat_map(|s| ["plain", "encrypted", "not known"].map(|c| (s, c)))
    {
        let plain = chat == "plain";
        let mut shell = shell::encrypted_hint(false, [1200, 900]);
        if chat != "encrypted" {
            let mut core = shell.model.lock();
            core.apply(ClientEvent::E2eeStatus {
                conv: ConvId::new("g:0"),
                status: None,
            });
            core.apply(ClientEvent::E2eeListed {
                peers: plain,
                groups: plain,
            });
        }
        shell.frames(4);
        let input = shell
            .text_at("@, Message Weekend hiking club")
            .expect("input");
        match surface {
            "sticker" | "gif" => {
                // The toolbar's first button, above the input.
                shell.press_at(egui::pos2(435.0, 829.0));
                let hint = if surface == "gif" {
                    let tab = shell.text_at("GIF").expect("the GIF tab");
                    shell.press_at(tab);
                    "gif.search"
                } else {
                    "composer.search_stickers"
                };
                let field = shell.text_at(crate::i18n::t(hint)).expect("the box");
                shell.press_at(field);
            }
            _ => {
                shell.click_at(input);
                shell.frames(2);
                shell.frame(vec![egui::Event::Text(format!("{surface} "))]);
            }
        }
        shell.frames(4);
        shell.commands();
        shell.frame(vec![egui::Event::Text("s3cret".into())]);
        shell.frames(40);
        let asked = shell.commands().iter().any(search);
        assert_eq!(asked, plain, "{surface}, {chat}: before Enter");
        if !plain {
            shell.frame(vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            shell.frames(10);
            let commands = shell.commands();
            assert!(commands.iter().any(search), "{surface}: {commands:?}");
        }
    }
}
