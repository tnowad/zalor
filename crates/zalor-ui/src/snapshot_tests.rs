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
struct Canvas {
    size: [usize; 2],
    pixels: Vec<[f32; 4]>,
}

/// The textures egui uploaded (the font atlas, mostly).
#[derive(Default)]
struct Textures(HashMap<TextureId, egui::ColorImage>);

impl Textures {
    fn apply<'a>(&mut self, set: impl IntoIterator<Item = (&'a TextureId, &'a [ImageDelta])>) {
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
    fn new(size: [usize; 2], fill: Color32) -> Self {
        let c = [fill.r(), fill.g(), fill.b(), fill.a()].map(|v| f32::from(v) / 255.0);
        Self {
            size,
            pixels: vec![c; size[0] * size[1]],
        }
    }

    fn draw(&mut self, primitives: &[ClippedPrimitive], textures: &Textures) {
        for clipped in primitives {
            let Primitive::Mesh(mesh) = &clipped.primitive else {
                continue;
            };
            let clip = clipped.clip_rect;
            for tri in mesh.indices.chunks_exact(3) {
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

    fn save(&self, path: &std::path::Path) {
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
fn sample_state() -> (State, ConvId) {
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
                text: "Is this the right parking lot?".into(),
                styles: Vec::new(),
                mentions: Vec::new(),
                quote: Some(ReplyQuote {
                    sender: Some(me()),
                    msg: None,
                    text: "I'll bring the first-aid kit".into(),
                    thumb_url: None,
                }),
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
    let (state, conv) = sample_state();
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    ctx.set_theme(theme);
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

#[test]
fn snapshot_renders_both_themes() {
    for (theme, name) in [
        (egui::Theme::Light, "conversation-light.png"),
        (egui::Theme::Dark, "conversation-dark.png"),
    ] {
        let canvas = render(theme, [1157, 1300], None);
        let p = crate::theme::palette_of(theme == egui::Theme::Dark);
        // The log's background shows between the bubbles.
        let bg = canvas.pixel(canvas.size[0] / 2, canvas.size[1] / 2);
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

mod shell {
    use std::sync::mpsc;

    use super::{Canvas, Color32, Pos2, Rect, Textures, vec2};
    use zalor_model::{
        Account, Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation,
        ConversationKind, IncomingMessage, MessageBody, MsgId, PinnedMessage, Preview, Profile,
        QrImage, Reactions, SpecialChat, Timestamp, TopMember, UserId,
    };

    use crate::app::UiApp;
    use crate::dialogs::{Dialog, Page};
    use crate::icons;
    use crate::model::{ModelCore, ModelOptions, SharedModel};

    pub(super) const SIZE: [usize; 2] = [1916, 931];

    /// A `UiApp` with a texture store, run frame by frame like a window would.
    pub(super) struct Shell {
        ctx: egui::Context,
        app: UiApp,
        textures: Textures,
        time: f64,
        last: Option<(Vec<egui::epaint::ClippedShape>, f32)>,
        commands: mpsc::Receiver<Command>,
        model: SharedModel,
    }

    impl Shell {
        pub(super) fn new(setup: impl FnOnce(&mut ModelCore)) -> Self {
            let (tx, commands) = mpsc::channel();
            let model = SharedModel::new(
                Box::new(tx),
                &ModelOptions {
                    auto_start_login: false,
                    ..ModelOptions::default()
                },
            );
            setup(&mut model.lock());
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            // `ZALOR_SNAPSHOT_THEME=dark` renders the same screens in the dark theme.
            ctx.set_theme(
                if std::env::var("ZALOR_SNAPSHOT_THEME").is_ok_and(|t| t == "dark") {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                },
            );
            let mut shell = Self {
                ctx,
                app: UiApp::new(model.clone()),
                textures: Textures::default(),
                time: 0.0,
                last: None,
                commands,
                model,
            };
            shell.frames(6);
            shell
        }

        pub(super) fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 1.0 / 60.0;
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(SIZE[0] as f32, SIZE[1] as f32));
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                time: Some(self.time),
                ..Default::default()
            };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(raw, |ui| app.draw(ui));
            self.textures.apply(
                out.textures_delta
                    .set
                    .iter()
                    .map(|(id, ds)| (id, ds.as_slice())),
            );
            out.textures_delta.clear();
            self.last = Some((out.shapes, out.pixels_per_point));
        }

        pub(super) fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.frame(Vec::new());
            }
        }

        /// The centre of the first painted text equal to `want`.
        fn text_at(&self, want: &str) -> Option<Pos2> {
            fn walk(shape: &egui::Shape, want: &str) -> Option<Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == want => {
                        Some(t.pos + t.galley.rect.center().to_vec2())
                    }
                    egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
                    _ => None,
                }
            }
            let (shapes, _) = self.last.as_ref()?;
            shapes.iter().find_map(|s| walk(&s.shape, want))
        }

        pub(super) fn click_at(&mut self, pos: Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            self.frame(vec![button(false)]);
            // Take the pointer away so no hover state is left, and let modals fade in.
            self.frame(vec![egui::Event::PointerGone]);
            self.frames(40);
        }

        pub(super) fn click_text(&mut self, label: &str) {
            let pos = self
                .text_at(label)
                .unwrap_or_else(|| panic!("{label:?} is not painted"));
            self.click_at(pos);
        }

        /// Moves the pointer to `pos` and lets hover state settle (nothing is clicked).
        pub(super) fn hover_at(&mut self, pos: Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frames(12);
        }

        /// A secondary click at `pos`; the pointer stays there so a context menu stays open.
        pub(super) fn right_click_at(&mut self, pos: Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            self.frame(vec![button(false)]);
            self.frames(30);
        }

        /// A click that keeps the pointer where it is (no `PointerGone`), for popups that close
        /// when the pointer leaves.
        pub(super) fn press_at(&mut self, pos: Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            self.frame(vec![button(false)]);
            self.frames(30);
        }

        /// Scrolls the widget under `pos` by `dy` points (negative scrolls down).
        pub(super) fn scroll_at(&mut self, pos: Pos2, dy: f32) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, dy),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
            }]);
            self.frames(10);
        }

        /// Runs frames with short sleeps so the picture decoder thread can finish.
        pub(super) fn settle(&mut self) {
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(25));
                self.frame(Vec::new());
                // Answer picture fetches from `media`, as the client would.
                while let Ok(command) = self.commands.try_recv() {
                    if let Command::FetchMedia { url } = command
                        && let Some(bytes) = PICTURES.with(|p| p.borrow().get(&url).cloned())
                    {
                        self.model
                            .lock()
                            .apply(ClientEvent::MediaLoaded { url, bytes });
                    }
                }
            }
        }

        pub(super) fn dialog(&self) -> Option<Dialog> {
            self.app.dialog()
        }

        pub(super) fn canvas(&self) -> Canvas {
            let (shapes, ppp) = self.last.clone().expect("a frame");
            let primitives = self.ctx.tessellate(shapes, ppp);
            let mut canvas = Canvas::new(SIZE, Color32::WHITE);
            canvas.draw(&primitives, &self.textures);
            canvas
        }
    }

    fn me() -> UserId {
        UserId::new("me")
    }

    fn ts(base: i64, minutes: i64) -> Timestamp {
        Timestamp(base + minutes * 60_000)
    }

    /// Local `hour:minute` `days_ago` days back, as epoch milliseconds.
    fn day_at(days_ago: u64, hour: u32, minute: u32) -> i64 {
        (chrono::Local::now().date_naive() - chrono::Days::new(days_ago))
            .and_hms_opt(hour, minute, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .earliest()
            .unwrap()
            .timestamp_millis()
    }

    fn msg(n: usize, sender: &str, ts: Timestamp, body: MessageBody) -> IncomingMessage {
        IncomingMessage {
            server_id: MsgId::new(format!("s{n}")),
            local_id: None,
            sender: UserId::new(sender),
            ts,
            body,
            reactions: Reactions::default(),
        }
    }

    fn sign_in(core: &mut ModelCore) {
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: me(),
            display_name: "Minh Khoa".into(),
            phone: Some("+84 900 000 000".into()),
            avatar_url: None,
        }));
        core.apply(ClientEvent::Connection(
            zalor_model::ConnectionState::Online,
        ));
    }

    const FRIENDS: [&str; 10] = [
        "An Binh",
        "Anh Dung",
        "Bao Chau",
        "Bich Dao",
        "Cam Ly",
        "Chi Mai",
        "Dang Quan",
        "Dieu Linh",
        "Duc Hai",
        "Gia Han",
    ];

    /// The chat list and friends of the main shell: groups and direct chats with unread counts,
    /// then the cloud notes.
    #[expect(clippy::too_many_lines, reason = "one literal per sample chat")]
    fn chats(core: &mut ModelCore, now: i64) {
        core.apply(ClientEvent::ProfilesLoaded(
            FRIENDS
                .iter()
                .enumerate()
                .map(|(i, name)| Profile {
                    user_id: UserId::new(format!("f{i}")),
                    display_name: (*name).into(),
                    avatar_url: None,
                })
                .collect(),
        ));
        // (name, group, unread, last sender, preview, minutes ago)
        let rows: [(&str, bool, u32, &str, &str, i64); 11] = [
            (
                "Weekend hiking club",
                true,
                3,
                "lan",
                "Bring water and a jacket",
                39,
            ),
            ("Dang Quan", false, 0, "me", "see you tomorrow", 7 * 60),
            (
                "Support desk",
                false,
                0,
                "lan",
                "Welcome back, you are signed in",
                8 * 60,
            ),
            (
                "Neighbourhood board",
                true,
                1,
                "lan",
                "notes from the meeting",
                10 * 60,
            ),
            (
                "Cooking team",
                true,
                0,
                "lan",
                "@All dinner at seven, who is in?",
                605,
            ),
            (
                "Spring trip 2027",
                true,
                0,
                "lan",
                "the booking is confirmed",
                11 * 60,
            ),
            ("Bich Dao", false, 5, "lan", "Missed video call", 12 * 60),
            ("Book swap", true, 0, "lan", "pick-up on Friday", 15 * 60),
            ("Cam Ly", false, 2, "lan", "Missed video call", 20 * 60),
            (
                "Study group 02",
                true,
                99,
                "lan",
                "open the shared sheet",
                26 * 60,
            ),
            ("Chi Mai", false, 0, "lan", "Thanks!", 3 * 24 * 60),
        ];
        let mut list = Vec::new();
        for (i, (name, group, unread, sender, text, ago)) in rows.iter().enumerate() {
            let kind = if *group {
                ConversationKind::Group {
                    member_count: 12 + u32::try_from(i).unwrap_or(0),
                }
            } else {
                ConversationKind::Direct {
                    peer: UserId::new(format!("f{}", i % FRIENDS.len())),
                }
            };
            let id = if *group {
                format!("g:{i}")
            } else {
                format!("u:{i}")
            };
            let mut c = Conversation::new(ConvId::new(id), kind, *name);
            c.unread = *unread;
            let at = Timestamp(now - ago * 60_000);
            c.last_activity = at;
            c.last_message = Some(Preview {
                sender: UserId::new(*sender),
                text: (*text).to_owned(),
                ts: at,
            });
            if *group {
                c.top_members = ["Lan", "An", "Binh"]
                    .iter()
                    .map(|n| TopMember {
                        user_id: UserId::new(n.to_lowercase()),
                        name: (*n).into(),
                        avatar_url: None,
                    })
                    .collect();
            }
            list.push(c);
        }
        let mut cloud = Conversation::new(
            ConvId::new("u:me"),
            ConversationKind::Direct { peer: me() },
            "My Documents",
        );
        cloud.special = SpecialChat::MyCloud;
        cloud.last_activity = Timestamp(now - 30 * 24 * 60 * 60_000);
        cloud.last_message = Some(Preview {
            sender: me(),
            text: "https://example.com/notes/page".into(),
            ts: cloud.last_activity,
        });
        list.push(cloud);
        core.apply(ClientEvent::ConversationsLoaded(list));
    }

    fn open(core: &mut ModelCore, conv: &str) {
        let commands = core.state_mut().open_conversation(&ConvId::new(conv));
        core.dispatch_all(commands);
    }

    fn file(name: &str, size: u64) -> MessageBody {
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::File,
            name: name.into(),
            size,
            url: Some(format!("https://cdn.test/{name}")),
            ..Attachment::default()
        })
    }

    /// The group: two long numbered lists from two members, and a pinned message.
    fn group_history(core: &mut ModelCore) {
        let list = |to: u32| {
            (1..=to)
                .map(|i| format!("{i}. Item number {i} of the plan"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let base = day_at(0, 8, 14);
        core.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("g:0"),
            messages: vec![
                msg(1, "an", ts(base, 0), MessageBody::Text(list(19))),
                msg(2, "lan", ts(base, 1), MessageBody::Text(list(20))),
            ],
            has_older: false,
        });
        core.apply(ClientEvent::PinsLoaded {
            conv: ConvId::new("g:0"),
            pins: vec![PinnedMessage {
                msg: MsgId::new("s1"),
                sender: UserId::new("lan"),
                sender_name: "Lan Pham".into(),
                preview: "Hello everyone, only ten days left before the trip and we will leave \
                          together by coach from the main square"
                    .into(),
                ts: ts(base, -600),
                pinned_at: ts(base, -500),
                pinned_by: None,
            }],
        });
    }

    /// The cloud notes: file cards, a link, a long gap within a day, a sent status.
    fn cloud_history(core: &mut ModelCore) {
        let aac =
            |n: usize, name: &str, size, m| msg(n, "me", ts(day_at(4, 12, 0), m), file(name, size));
        core.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("u:me"),
            messages: vec![
                msg(1, "me", ts(day_at(6, 15, 57), 0), file("final_mix.mp4", 13_200_000)),
                aac(2, "REC_20261104_004430_1.aac", 36_490, 0),
                aac(3, "REC_20261104_004430.aac", 36_490, 5),
                aac(4, "REC_20261104_020232.aac", 3_190_000, 9),
                msg(5, "me", ts(day_at(2, 14, 18), 0), file("team-intro-0001.mp4", 27_550_000)),
                msg(
                    6,
                    "me",
                    ts(day_at(2, 15, 38), 0),
                    MessageBody::Text(
                        "https://example.com/notes/page-4a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f?source=copy_link"
                            .into(),
                    ),
                ),
            ],
            has_older: false,
        });
    }

    fn main_shell(core: &mut ModelCore) {
        sign_in(core);
        chats(core, chrono::Local::now().timestamp_millis());
    }

    pub(super) fn login() -> Shell {
        Shell::new(|core| {
            let command = core.state_mut().start_qr_login();
            core.dispatch(command);
            core.apply(ClientEvent::QrReady {
                image: QrImage::Modules {
                    size: 33,
                    dark: (0..33 * 33).map(|i| (i * 7 + i / 33) % 3 == 0).collect(),
                },
                expires_at: Some(Timestamp(chrono::Local::now().timestamp_millis() + 100_000)),
            });
        })
    }

    pub(super) fn empty() -> Shell {
        Shell::new(main_shell)
    }

    pub(super) fn group() -> Shell {
        Shell::new(|core| {
            main_shell(core);
            open(core, "g:0");
            group_history(core);
        })
    }

    pub(super) fn cloud() -> Shell {
        Shell::new(|core| {
            main_shell(core);
            open(core, "u:me");
            cloud_history(core);
        })
    }

    pub(super) fn account() -> Shell {
        let mut shell = cloud();
        // The rail's own avatar.
        shell.click_at(Pos2::new(crate::rail::WIDTH / 2.0, 36.0));
        assert_eq!(shell.dialog(), Some(Dialog::Account));
        shell
    }

    pub(super) fn settings() -> Shell {
        let mut shell = cloud();
        shell.click_text(icons::GEAR_SIX);
        assert_eq!(shell.dialog(), Some(Dialog::Settings(Page::General)));
        shell
    }

    pub(super) fn contacts() -> Shell {
        let mut shell = empty();
        shell.click_text(icons::ADDRESS_BOOK);
        shell
    }

    // --- Scenes for the screens added to the reference later ---------------------------------

    /// A PNG of `w` x `h` pixels: a diagonal gradient between two colours with a few stripes.
    fn png(w: u32, h: u32, a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            let t = (x + y) as f32 / (w + h) as f32;
            let stripe = (x / 24 + y / 24) % 2 == 0;
            let mix = |i: usize| {
                let v = f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t;
                (if stripe { v } else { v * 0.88 }) as u8
            };
            image::Rgba([mix(0), mix(1), mix(2), 255])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png)
            .expect("encode a PNG");
        out.into_inner()
    }

    thread_local! {
        /// Pictures by URL, served to the UI's fetches by [`Shell::settle`].
        static PICTURES: std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>> =
            std::cell::RefCell::default();
    }

    fn media(_core: &mut ModelCore, url: &str, w: u32, h: u32, a: [u8; 3], b: [u8; 3]) {
        PICTURES.with(|p| p.borrow_mut().insert(url.into(), png(w, h, a, b)));
    }

    fn photo(url: &str, w: u32, h: u32) -> MessageBody {
        MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image {
                width: w,
                height: h,
            },
            name: String::new(),
            url: Some(url.into()),
            full_url: Some(url.into()),
            ..Attachment::default()
        })
    }

    fn react(mut m: IncomingMessage, icon: &str, who: &[&str]) -> IncomingMessage {
        for w in who {
            m.reactions.add(icon, &UserId::new(*w), 1);
        }
        m
    }

    /// Links with a preview and reactions, a name card, a sticker: the official client's
    /// message kinds beyond text and files, in one group.
    fn rich_history(core: &mut ModelCore) {
        let base = day_at(0, 11, 20);
        media(core, "https://cdn.test/st.png", 160, 160, [255, 190, 60], [230, 90, 60]);
        let link = |n, sender, m, host: &str, title: &str, desc: &str| {
            msg(
                n,
                sender,
                ts(base, m),
                MessageBody::Link(zalor_model::LinkPreview {
                    url: format!("https://{host}/page"),
                    title: title.into(),
                    description: desc.into(),
                    thumb_url: None,
                    site: host.into(),
                }),
            )
        };
        core.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("g:0"),
            messages: vec![
                link(
                    1,
                    "lan",
                    0,
                    "example.org",
                    "Coach bot",
                    "You can contact the helper bot right away.",
                ),
                react(
                    link(
                        2,
                        "me",
                        10,
                        "demo.example.net",
                        "Project web demo",
                        "The client's web demo, with scripted data and no account.",
                    ),
                    "\u{2764}",
                    &["lan"],
                ),
                msg(
                    3,
                    "me",
                    ts(base, 12),
                    MessageBody::Contact(zalor_model::ContactCard {
                        user_id: Some(UserId::new("f6")),
                        name: "Dang Quan".into(),
                        avatar_url: None,
                        detail: String::new(),
                    }),
                ),
                msg(
                    4,
                    "me",
                    ts(base, 15),
                    MessageBody::Sticker(zalor_model::Sticker {
                        id: 7,
                        category: 1,
                        url: Some("https://cdn.test/st.png".into()),
                    }),
                ),
            ],
            has_older: false,
        });
    }

    /// A poll notice and card, a recalled message, a reaction chip with several icons, and four
    /// photos (the viewer and the storage view use them).
    fn poll_history(core: &mut ModelCore) {
        let base = day_at(0, 21, 5);
        let hues = [
            ([250, 160, 90], [200, 60, 50]),
            ([90, 170, 250], [30, 70, 160]),
            ([120, 210, 140], [30, 120, 90]),
            ([240, 200, 90], [160, 90, 30]),
        ];
        for (i, (a, b)) in hues.iter().enumerate() {
            let (w, h) = if i % 2 == 0 { (520, 380) } else { (380, 520) };
            media(core, &format!("https://cdn.test/p{i}.png"), w, h, *a, *b);
        }
        let mut msgs = vec![
            msg(1, "lan", ts(base, -60), MessageBody::Recalled),
            react(
                msg(
                    2,
                    "an",
                    ts(base, -50),
                    MessageBody::Text("@All we all sing this one at the end of the evening".into()),
                ),
                "\u{2764}",
                &["lan", "an"],
            ),
        ];
        for i in 0..4_usize {
            let (w, h) = if i % 2 == 0 { (520, 380) } else { (380, 520) };
            msgs.push(msg(
                10 + i,
                "lan",
                ts(base, -40 + i as i64),
                photo(&format!("https://cdn.test/p{i}.png"), w, h),
            ));
        }
        msgs.push(msg(
            20,
            "an",
            ts(base, 0),
            MessageBody::Poll(zalor_model::Poll {
                question: "Which seat do you want on the coach?".into(),
                event: Some("An voted in the poll: Which seat do you want on the coach?".into()),
                poll_id: None,
            }),
        ));
        msgs.push(msg(
            21,
            "an",
            ts(base, 1),
            MessageBody::Poll(zalor_model::Poll {
                question: "Which seat do you want on the coach?".into(),
                event: None,
                poll_id: None,
            }),
        ));
        core.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("g:0"),
            messages: msgs,
            has_older: false,
        });
    }

    /// Members, an owner and the settings of group `g:0`, as the model would hold them once
    /// the group dialogs asked.
    fn group_members(core: &mut ModelCore) {
        let ids = ["lan", "an", "binh", "f0", "f1", "f2", "f3", "f4"];
        let names = [
            "Lan Pham", "An Tran", "Binh Le", "An Binh", "Anh Dung", "Bao Chau", "Bich Dao",
            "Cam Ly",
        ];
        let profiles = ids
            .iter()
            .zip(names)
            .map(|(id, name)| Profile {
                user_id: UserId::new(*id),
                display_name: name.into(),
                avatar_url: None,
            })
            .collect();
        core.apply(ClientEvent::GroupMembersLoaded {
            conv: ConvId::new("g:0"),
            members: zalor_model::GroupMembers {
                members: ids.iter().map(|i| UserId::new(*i)).collect(),
                admins: vec![UserId::new("an")],
                owner: Some(UserId::new("lan")),
            },
            profiles,
        });
        core.apply(ClientEvent::GroupAdmin(
            zalor_model::group_admin::AdminEvent::Loaded {
                conv: ConvId::new("g:0"),
                description: String::new(),
                settings: zalor_model::group_admin::GroupSettings {
                    enable_msg_history: true,
                    sign_admin_msg: true,
                    ..Default::default()
                },
                link: None,
                pending: Vec::new(),
                blocked: Vec::new(),
                profiles: Vec::new(),
            },
        ));
    }

    fn group_with(history: fn(&mut ModelCore)) -> Shell {
        Shell::new(move |core| {
            main_shell(core);
            open(core, "g:0");
            history(core);
            group_members(core);
        })
    }

    pub(super) fn rich() -> Shell {
        let mut shell = group_with(rich_history);
        shell.settle();
        shell
    }

    pub(super) fn polls() -> Shell {
        let mut shell = group_with(poll_history);
        shell.settle();
        shell
    }

    /// The right-click menu on the last (outgoing) bubble of the rich group.
    pub(super) fn message_menu() -> Shell {
        let mut shell = rich();
        shell.right_click_at(Pos2::new(1390.0, 380.0));
        shell
    }

    /// The pointer on a bubble: the hover buttons and the react button.
    pub(super) fn message_hover() -> Shell {
        let mut shell = rich();
        shell.hover_at(Pos2::new(1390.0, 380.0));
        shell
    }

    /// The emoji picker, from the smiley at the composer's right end.
    pub(super) fn emoji() -> Shell {
        let mut shell = rich();
        shell.press_at(Pos2::new(1507.0, 906.0));
        shell
    }

    /// The sticker panel, from the toolbar's first button.
    pub(super) fn stickers() -> Shell {
        let mut shell = rich();
        shell.press_at(Pos2::new(433.0, 862.0));
        shell
    }

    /// The name card picker, from the toolbar's fourth button.
    pub(super) fn name_card() -> Shell {
        let mut shell = rich();
        shell.press_at(Pos2::new(565.0, 862.0));
        shell
    }

    /// "Add members", from the info panel's quick action.
    pub(super) fn add_members() -> Shell {
        let mut shell = rich();
        // The header person-plus button; the info panel quick action does nothing yet.
        shell.click_at(Pos2::new(1469.0, 35.0));
        shell
    }

    /// The member list, from the info panel's row.
    pub(super) fn members() -> Shell {
        let mut shell = rich();
        shell.click_at(Pos2::new(1660.0, 448.0));
        shell
    }

    /// The group settings, from the quick action next to Add members.
    pub(super) fn manage_group() -> Shell {
        let mut shell = rich();
        // The Group settings row; the quick action beside Add members does nothing yet.
        shell.click_at(Pos2::new(1666.0, 486.0));
        shell
    }

    /// The info panel scrolled to its end.
    pub(super) fn panel_bottom() -> Shell {
        let mut shell = polls();
        shell.scroll_at(Pos2::new(1744.0, 600.0), -3000.0);
        shell
    }

    /// The image viewer opened on a photo of the poll group.
    pub(super) fn viewer() -> Shell {
        let mut shell = polls();
        shell.click_at(Pos2::new(600.0, 400.0));
        shell.settle();
        shell
    }

    /// The storage view of the group's photos, opened from the info panel's "View all".
    pub(super) fn storage() -> Shell {
        let mut shell = polls();
        shell.scroll_at(Pos2::new(1744.0, 600.0), -3000.0);
        shell.click_text("View all");
        shell.settle();
        shell
    }

    /// A direct chat, with the info panel closed.
    pub(super) fn direct() -> Shell {
        Shell::new(|core| {
            main_shell(core);
            open(core, "u:1");
            let base = day_at(0, 9, 30);
            core.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new("u:1"),
                messages: vec![
                    msg(1, "f1", ts(base, 0), MessageBody::Text("Are we still on for tomorrow?".into())),
                    msg(2, "me", ts(base, 2), MessageBody::Text("Yes, see you at nine.".into())),
                    msg(3, "f1", ts(base, 3), MessageBody::Text("Great, bring the notes".into())),
                ],
                has_older: false,
            });
        })
    }
}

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
        ("msgmenu", shell::message_menu),
        ("msghover", shell::message_hover),
        ("emoji", shell::emoji),
        ("stickers", shell::stickers),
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
