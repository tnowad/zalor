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
        /// The window's size.
        size: [usize; 2],
        time: f64,
        last: Option<(Vec<egui::epaint::ClippedShape>, f32)>,
        commands: mpsc::Receiver<Command>,
        model: SharedModel,
    }

    impl Shell {
        pub(super) fn new(setup: impl FnOnce(&mut ModelCore)) -> Self {
            Self::with_mutes(setup, &[])
        }

        /// A shell whose settings mute `muted` conversations.
        pub(super) fn with_mutes(setup: impl FnOnce(&mut ModelCore), muted: &[&str]) -> Self {
            Self::build(setup, muted, SIZE)
        }

        fn build(setup: impl FnOnce(&mut ModelCore), muted: &[&str], size: [usize; 2]) -> Self {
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
                app: UiApp::new(model.clone()).with_app_prefs(crate::app_prefs::AppPrefs {
                    mutes: {
                        let mut list = crate::mute::MuteList::default();
                        for conv in muted {
                            list.mute(conv, crate::mute::FOREVER);
                        }
                        std::sync::Arc::new(list)
                    },
                    mutes_synced: true,
                    ..crate::app_prefs::AppPrefs::default()
                }),
                textures: Textures::default(),
                size,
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
            let screen =
                Rect::from_min_size(Pos2::ZERO, vec2(self.size[0] as f32, self.size[1] as f32));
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

        /// Lets `seconds` of the clock pass with the window idle (transient overlays such as the
        /// log's floating day pill fade out).
        pub(super) fn idle(&mut self, seconds: f64) {
            self.time += seconds;
            self.frames(3);
        }

        pub(super) fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.frame(Vec::new());
            }
        }

        /// The centre of the first painted text equal to `want`.
        pub(super) fn text_at(&self, want: &str) -> Option<Pos2> {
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

        /// The rightmost place `want` is painted: in a dialog rather than the chat list.
        pub(super) fn rightmost_text(&self, want: &str) -> Option<Pos2> {
            fn walk(shape: &egui::Shape, want: &str, out: &mut Vec<Pos2>) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == want => {
                        out.push(t.pos + t.galley.rect.center().to_vec2());
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, want, out)),
                    _ => {}
                }
            }
            let mut out = Vec::new();
            for s in &self.last.as_ref()?.0 {
                walk(&s.shape, want, &mut out);
            }
            out.into_iter().max_by(|a, b| a.x.total_cmp(&b.x))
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

        /// The commands the window has given the client so far.
        pub(super) fn commands(&mut self) -> Vec<Command> {
            std::iter::from_fn(|| self.commands.try_recv().ok()).collect()
        }

        pub(super) fn security_notice(
            &self,
            conv: &str,
        ) -> Option<zalor_model::e2ee::SecurityNotice> {
            self.model
                .lock()
                .state()
                .security_notice(&ConvId::new(conv))
                .cloned()
        }

        pub(super) fn dialog(&self) -> Option<Dialog> {
            self.app.dialog()
        }

        pub(super) fn canvas(&self) -> Canvas {
            let (shapes, ppp) = self.last.clone().expect("a frame");
            let primitives = self.ctx.tessellate(shapes, ppp);
            let mut canvas = Canvas::new(self.size, Color32::WHITE);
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

    /// An encrypted chat with what it tells about trust: the notices, and messages that came in
    /// the clear.
    fn trust(conv: &str, notice: zalor_model::e2ee::SecurityNotice, size: [usize; 2]) -> Shell {
        Shell::build(
            |core| {
                main_shell(core);
                let id = ConvId::new(conv);
                open(core, conv);
                core.apply(ClientEvent::E2eeStatus {
                    conv: id.clone(),
                    status: Some(zalor_model::E2eeStatus::Ready),
                });
                core.apply(ClientEvent::Unencrypted {
                    msgs: vec![MsgId::new("s2"), MsgId::new("s4")],
                });
                let base = day_at(0, 9, 10);
                let text = |t: &str| MessageBody::Text(t.into());
                core.apply(ClientEvent::HistoryLoaded {
                    conv: id.clone(),
                    messages: vec![
                        msg(1, "f0", ts(base, 0), text("The tickets are booked")),
                        msg(2, "f0", ts(base, 1), text("Send the money to this account")),
                        msg(3, "me", ts(base, 3), text("Which one?")),
                        msg(
                            4,
                            "f1",
                            ts(base, 5),
                            photo("https://cdn.test/a.jpg", 240, 160),
                        ),
                        msg(
                            5,
                            "me",
                            ts(base, 6),
                            MessageBody::RichText(zalor_model::RichText {
                                text: "Is this one from you?".into(),
                                quote: Some(zalor_model::ReplyQuote {
                                    sender: Some(UserId::new("f0")),
                                    msg: Some(MsgId::new("s2")),
                                    text: "Send the money to this account".into(),
                                    thumb_url: None,
                                }),
                                ..zalor_model::RichText::default()
                            }),
                        ),
                    ],
                    has_older: false,
                });
                core.apply(ClientEvent::E2eeNotice { conv: id, notice });
            },
            &[],
            size,
        )
    }

    pub(super) fn trust_key(size: [usize; 2]) -> Shell {
        let notice = zalor_model::e2ee::SecurityNotice {
            changed: vec![UserId::new("f0")],
            added: vec![UserId::new("f1"), UserId::new("f2")],
            off: false,
        };
        trust("g:0", notice, size)
    }

    pub(super) fn trust_off(size: [usize; 2]) -> Shell {
        let notice = zalor_model::e2ee::SecurityNotice {
            off: true,
            ..Default::default()
        };
        trust("u:1", notice, size)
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

    #[test]
    fn the_tools_tile_opens_its_menu_and_the_quick_message_manager() {
        let mut shell = cloud();
        // The tile above Settings: 15 px of margin, one 48 px tile and the 8 px gap below it.
        let tile = Pos2::new(
            crate::rail::WIDTH / 2.0,
            SIZE[1] as f32 - 15.0 - 48.0 - 8.0 - 24.0,
        );
        shell.press_at(tile);
        assert!(shell.text_at("Quick messages").is_some());
        assert!(shell.text_at("Manage labels…").is_some());
        shell.click_text("Quick messages");
        assert!(shell.text_at("Quick messages (0/50)").is_some());
    }

    #[test]
    fn translating_a_message_asks_once_and_shows_the_answer() {
        let mut shell = group();
        let conv = zalor_model::ConvId::new("g:0");
        let (uid, text) = {
            let model = shell.model.lock();
            let window = model.state().messages(&conv).unwrap();
            window
                .iter()
                .find_map(|m| {
                    let text = m.body.text()?;
                    zalor_model::translate::detect(text)?;
                    Some((m.uid, text.to_owned()))
                })
                .unwrap()
        };
        {
            let mut core = shell.model.lock();
            let prefs = shell.app.settings_prefs().clone();
            shell.app.translate_ui().open(&mut core, &conv, uid, &prefs);
        }
        shell.frames(3);
        assert!(shell.text_at("Allow").is_some());
        shell.click_text("Allow");
        let req = shell.model.lock().state().translation().unwrap().req;
        shell.model.lock().apply(ClientEvent::Translate(
            zalor_model::translate::TranslateEvent {
                req,
                result: Ok(format!("translated: {text}")),
            },
        ));
        shell.frames(12);
        assert!(shell.text_at("Copy translation").is_some());
        assert!(shell.text_at("Translated by Zalo AI").is_some());
        assert!(shell.app.settings_prefs().translate_allowed.contains("g:0"));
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
        media(
            core,
            "https://cdn.test/st.png",
            160,
            160,
            [255, 190, 60],
            [230, 90, 60],
        );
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
                    sticker_pack: None,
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
                ts(base, -40 + i64::try_from(i).unwrap_or(0)),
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
        if let Some(sheet) = sprite_from_env() {
            crate::emoji_art::install(&shell.ctx, sheet);
        }
        shell.settle();
        shell
    }

    /// Zalo's real sprite sheet for a look at the pictures, from the folder named by
    /// `ZALOR_EMOJI_SPRITE_DIR` (`emoji.png` and `cells.tsv`, lines of `key<TAB>col<TAB>row`).
    /// Without the variable the scenes draw with zalor's own art, as the app does offline. The
    /// sheet is Zalo's and is never part of the repository or the tests.
    fn sprite_from_env() -> Option<zalor_model::EmojiSheet> {
        let dir = std::path::PathBuf::from(std::env::var_os("ZALOR_EMOJI_SPRITE_DIR")?);
        let image = image::open(dir.join("emoji.png")).ok()?.into_rgba8();
        let (width, height) = image.dimensions();
        let cells = std::fs::read_to_string(dir.join("cells.tsv")).ok()?;
        let cells: std::collections::HashMap<String, (u16, u16)> = cells
            .lines()
            .filter_map(|line| {
                let mut it = line.split('\t');
                Some((
                    it.next()?.to_owned(),
                    (it.next()?.parse().ok()?, it.next()?.parse().ok()?),
                ))
            })
            .collect();
        Some(zalor_model::EmojiSheet {
            width,
            height,
            rgba: image.into_raw().into(),
            columns: 51,
            cells: std::sync::Arc::new(cells),
        })
    }

    pub(super) fn polls() -> Shell {
        let mut shell = group_with(poll_history);
        shell.settle();
        shell
    }

    /// What `poll_card` and the poll dialog scenes show, the layout of the reference's poll
    /// screens with made-up people and text: a card left over from a long message, vote notices
    /// that fold into one ("View more"), a join notice, a mention, and on the next day more vote
    /// notices, the close notice and the poll's card with its results.
    fn poll_card_history(core: &mut ModelCore) {
        use zalor_model::group_tools::{Poll as BoardPoll, PollOption, ToolEvent};
        let day = day_at(1, 22, 57);
        let next = day_at(0, 8, 20);
        let event = |n, who: &str, text: &str, at| {
            msg(
                n,
                who,
                at,
                MessageBody::Poll(zalor_model::Poll {
                    question: String::new(),
                    event: Some(text.into()),
                    poll_id: Some(7),
                }),
            )
        };
        let question = "Sunday lunch: where shall we eat?";
        let voted = |who: &str| format!("{who} voted in the poll: Sunday lunch: wher\u{2026}");
        let messages = vec![
            msg(
                1,
                "an",
                ts(day, -400),
                MessageBody::Text(
                    "Booked the small hall for the whole afternoon, so nobody has to rush. \
                     Please bring chairs if you have spare ones."
                        .into(),
                ),
            ),
            event(2, "lan", &voted("Lan Pham"), ts(day, -2)),
            event(3, "an", &voted("An Tran"), ts(day, -1)),
            event(4, "binh", &voted("Binh Le"), ts(day, 0)),
            msg(
                5,
                "lan",
                ts(day, 40),
                MessageBody::Notice("Bao Chau was added to the group by Lan Pham".into()),
            ),
            msg(
                6,
                "binh",
                ts(day, 95),
                MessageBody::Text("@Bao Chau @Cam Ly please vote for Sunday lunch".into()),
            ),
            event(7, "lan", &voted("Lan Pham"), ts(next, 0)),
            event(8, "an", &voted("An Tran"), ts(next, 1)),
            event(
                9,
                "lan",
                "Lan Pham closed the poll: Sunday lunch: wher\u{2026}",
                ts(next, 2),
            ),
            msg(
                10,
                "lan",
                ts(next, 3),
                MessageBody::Poll(zalor_model::Poll {
                    question: question.into(),
                    event: None,
                    poll_id: Some(7),
                }),
            ),
        ];
        core.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("g:0"),
            messages,
            has_older: false,
        });
        let option = |id, content: &str, votes, voted| PollOption {
            id,
            content: content.into(),
            votes,
            voted,
            voters: Vec::new(),
        };
        core.apply(ClientEvent::GroupTools(ToolEvent::Loaded {
            conv: ConvId::new("g:0"),
            polls: Some(vec![BoardPoll {
                id: 7,
                conv: ConvId::new("g:0"),
                creator: UserId::new("lan"),
                question: question.into(),
                options: vec![
                    option(1, "The noodle place by the lake", 14, true),
                    option(2, "Rice and grilled fish downtown", 1, false),
                ],
                multi: true,
                allow_add: true,
                closed: true,
                deadline: Some(Timestamp(day_at(0, 0, 0))),
                created: Timestamp(day),
                joined: true,
                voter_count: 15,
                ..BoardPoll::default()
            }]),
            reminders: None,
            notes: None,
        }));
    }

    /// The poll card and its notices: picture-5 of the reference.
    pub(super) fn poll_card() -> Shell {
        let mut shell = group_with(poll_card_history);
        shell.settle();
        shell
    }

    /// "View votes" on the card: the poll's details dialog.
    pub(super) fn poll_details() -> Shell {
        let mut shell = poll_card();
        shell.click_text("View votes");
        shell.settle();
        shell
    }

    /// The info panel's "Note, pin, poll" row opened: the poll as the narrow column shows it.
    pub(super) fn poll_panel() -> Shell {
        let mut shell = poll_card();
        shell.click_text("Note, pin, poll");
        shell
    }

    /// The "Create Poll" dialog, narrow: picture-6.
    pub(super) fn poll_create() -> Shell {
        let mut shell = poll_card();
        shell.app.open_create_poll(&ConvId::new("g:0"));
        shell.frames(30);
        shell
    }

    /// The dialog filled in with three options and a deadline, its picker open: what picture-6
    /// and 7 do not show (Create enabled, a removable option, the calendar).
    pub(super) fn poll_create_filled() -> Shell {
        let mut shell = poll_create_advanced();
        if let Some(form) = shell.app.poll_form_mut() {
            form.draft.question = "Sunday lunch: where shall we eat?".into();
            form.draft.options = vec![
                "The noodle place by the lake".into(),
                "Rice and grilled fish downtown".into(),
                String::new(),
            ];
            form.draft.hide_results = true;
        }
        shell.frames(10);
        shell.press_at(Pos2::new(1190.0, 359.0));
        shell
    }

    /// The poll scenes in Vietnamese (longer labels).
    pub(super) fn poll_card_vi() -> Shell {
        crate::i18n::with_lang(crate::i18n::Lang::Vi, poll_card)
    }

    pub(super) fn poll_create_advanced_vi() -> Shell {
        crate::i18n::with_lang(crate::i18n::Lang::Vi, poll_create_advanced)
    }

    /// The same dialog with its settings column opened by the gear: picture-7.
    pub(super) fn poll_create_advanced() -> Shell {
        let mut shell = poll_create();
        shell.click_at(Pos2::new(754.0, 653.0));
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

    /// A direct chat with emoji in the messages: Zalo's text codes, Unicode emoji and reactions.
    pub(super) fn emoji_inline() -> Shell {
        let mut shell = Shell::new(|core| {
            main_shell(core);
            open(core, "u:1");
            let base = day_at(0, 9, 30);
            let text =
                |n, sender, m, t: &str| msg(n, sender, ts(base, m), MessageBody::Text(t.into()));
            let mut reacted = text(3, "f1", 3, "Great, see you there /-strong");
            reacted.reactions.add("\u{1f606}", &UserId::new("me"), 1);
            reacted.reactions.add("\u{2764}", &UserId::new("f1"), 1);
            reacted.reactions.add("\u{1f44d}", &UserId::new("f1"), 1);
            core.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new("u:1"),
                messages: vec![
                    text(1, "f1", 0, "Are we still on for tomorrow? :) :d"),
                    text(
                        2,
                        "me",
                        2,
                        "Yes! /-heart see you at nine \u{1f600} \u{1f44d}\u{1f3fd}",
                    ),
                    reacted,
                    text(4, "me", 5, ":-(( I forgot the notes ;-d :v \u{1f62d}"),
                ],
                has_older: false,
            });
        });
        if let Some(sheet) = sprite_from_env() {
            crate::emoji_art::install(&shell.ctx, sheet);
        }
        shell.settle();
        shell
    }

    /// The emoji picker after two picks (the crying face, then the grin), so "Recent" shows.
    pub(super) fn emoji_recent() -> Shell {
        let mut shell = emoji();
        shell.click_at(Pos2::new(1400.0, 566.0));
        shell.click_at(Pos2::new(1400.0, 678.0));
        shell
    }

    /// The sticker panel, from the toolbar's first button.
    pub(super) fn stickers() -> Shell {
        let mut shell = rich();
        shell.press_at(Pos2::new(433.0, 862.0));
        shell
    }

    /// The sticker panel with packs, a recent list, pictures and a sprite sheet (every sticker
    /// shares one picture and one sheet).
    pub(super) fn stickers_filled() -> Shell {
        use zalor_model::{StickerInfo, StickerPack};
        let mut shell = Shell::new(|core| {
            main_shell(core);
            open(core, "g:0");
            rich_history(core);
            group_members(core);
            let still = "https://cdn.test/st.png";
            let sprite = "https://cdn.test/sprite.png";
            media(core, sprite, 1280, 160, [60, 120, 255], [255, 60, 120]);
            let sticker = |id: u64, cate: u64| StickerInfo {
                id,
                cate_id: cate,
                kind: 7,
                url: Some(still.into()),
                sprite_url: Some(sprite.into()),
                text: String::new(),
                total_frames: 8,
                interval_ms: 100,
                fkey: 0,
            };
            let state = core.state_mut();
            state.apply(ClientEvent::StickerPacksLoaded(
                (1..=3)
                    .map(|id| StickerPack {
                        id,
                        name: format!("Gau {id}"),
                        icon_url: Some(still.into()),
                        total: 10,
                    })
                    .collect(),
            ));
            state.apply(ClientEvent::RecentStickersLoaded(
                (90..93).map(|i| sticker(i, 1)).collect(),
            ));
            for pack in 1..=2 {
                state.apply(ClientEvent::StickersLoaded {
                    pack,
                    stickers: (0..10).map(|i| sticker(pack * 10 + i, pack)).collect(),
                });
            }
            // The sticker of the log has its sprite too.
            state.apply(ClientEvent::StickerLoaded(sticker(7, 1)));
        });
        shell.settle();
        shell.press_at(Pos2::new(433.0, 862.0));
        shell.settle();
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
                    msg(
                        1,
                        "f1",
                        ts(base, 0),
                        MessageBody::Text("Are we still on for tomorrow?".into()),
                    ),
                    msg(
                        2,
                        "me",
                        ts(base, 2),
                        MessageBody::Text("Yes, see you at nine.".into()),
                    ),
                    msg(
                        3,
                        "f1",
                        ts(base, 3),
                        MessageBody::Text("Great, bring the notes".into()),
                    ),
                ],
                has_older: false,
            });
        })
    }

    // --- The three reference screens (picture-1..3 of the official client), with invented data ---

    /// A 96 px avatar picture: a diagonal gradient with a head and shoulders silhouette.
    fn avatar_png(seed: usize) -> Vec<u8> {
        const HUES: [([u8; 3], [u8; 3]); 8] = [
            ([245, 190, 90], [200, 110, 40]),
            ([110, 170, 230], [40, 90, 170]),
            ([150, 200, 140], [50, 120, 80]),
            ([235, 140, 150], [170, 60, 90]),
            ([190, 160, 230], [100, 70, 170]),
            ([120, 120, 130], [50, 55, 70]),
            ([240, 220, 150], [190, 150, 70]),
            ([130, 210, 210], [40, 130, 150]),
        ];
        let (a, b) = HUES[seed % HUES.len()];
        let img = image::RgbaImage::from_fn(96, 96, |x, y| {
            let t = (x + y) as f32 / 190.0;
            let mix = |i: usize| (f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t) as u8;
            let (fx, fy) = (x as f32 - 48.0, y as f32);
            let head = fx * fx + (fy - 38.0) * (fy - 38.0) < 15.0 * 15.0;
            let body = (fx / 34.0).powi(2) + ((fy - 98.0) / 34.0).powi(2) < 1.0;
            if head || body {
                image::Rgba([245, 236, 228, 255])
            } else {
                image::Rgba([mix(0), mix(1), mix(2), 255])
            }
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png)
            .expect("encode a PNG");
        out.into_inner()
    }

    fn avatar_url(n: usize) -> String {
        let url = format!("https://cdn.test/avatar{n}.png");
        PICTURES.with(|p| {
            p.borrow_mut()
                .entry(url.clone())
                .or_insert_with(|| avatar_png(n));
        });
        url
    }

    fn person(id: &str, name: &str, pic: usize) -> Profile {
        Profile {
            user_id: UserId::new(id),
            display_name: name.into(),
            avatar_url: Some(avatar_url(pic)),
        }
    }

    /// One chat-list row of the reference.
    struct Row {
        id: &'static str,
        name: &'static str,
        /// Member count of a group; `None` for a direct chat.
        group: Option<u32>,
        unread: u32,
        sender: &'static str,
        preview: &'static str,
        mins: i64,
        /// A picture of its own (a group with one shows the people glyph).
        own_picture: Option<usize>,
        /// Label colour.
        label: Option<&'static str>,
        muted: bool,
    }

    #[expect(clippy::too_many_lines, reason = "one literal per sample chat")]
    fn ref_rows(third: bool) -> Vec<Row> {
        let r = |id, name, group, unread, sender, preview, mins| Row {
            id,
            name,
            group,
            unread,
            sender,
            preview,
            mins,
            own_picture: None,
            label: None,
            muted: false,
        };
        let mut rows = vec![
            r(
                "g:hike",
                "Weekend hiking club",
                Some(10),
                2,
                "duyen",
                "@Hoang Duc magic trick",
                8,
            ),
            Row {
                label: Some("#f5b800"),
                own_picture: Some(0),
                ..r("u:bao", "Tran Bao", None, 1, "bao", "Yes", 24)
            },
            r(
                "g:sci",
                "\u{2764}\u{fe0f}SCIENCE CLUB TALKS 2027",
                Some(32),
                2,
                "phuc",
                "Cap cuu roi, can gap",
                if third { 60 } else { 36 },
            ),
            Row {
                label: Some("#0068ff"),
                ..r(
                    "g:lunch",
                    "Lunch crew",
                    Some(40),
                    7,
                    "huong",
                    "Order lunch for us",
                    48,
                )
            },
            Row {
                own_picture: Some(1),
                ..r(
                    "u:pham",
                    "Pham Duong",
                    None,
                    0,
                    "me",
                    "Thanks a lot",
                    if third { 120 } else { 60 },
                )
            },
            Row {
                own_picture: Some(5),
                muted: true,
                ..r(
                    "g:mkt",
                    "Market watch 02",
                    Some(12),
                    7,
                    "khanh",
                    "ALL NEWS FROM THE MARKET TODAY AND",
                    if third { 120 } else { 60 },
                )
            },
            Row {
                own_picture: Some(4),
                muted: true,
                ..r(
                    "g:stock",
                    "Stock tips club",
                    Some(25),
                    7,
                    "khac",
                    "[Image]",
                    if third { 120 } else { 60 },
                )
            },
            Row {
                own_picture: Some(2),
                ..r("u:tam", "Nhu Tam", None, 0, "me", "Yesssssssssss", 120)
            },
            Row {
                own_picture: Some(6),
                label: Some("#f5b800"),
                ..r(
                    "u:law",
                    "OFFICIAL - Phan Law Viet",
                    None,
                    2,
                    "law",
                    "Huni: @Phan Van Trieu Da cua em",
                    if third { 180 } else { 120 },
                )
            },
        ];
        if third {
            rows.push(Row {
                own_picture: Some(3),
                ..r(
                    "u:thinh",
                    "Thinh Le",
                    None,
                    0,
                    "thinh",
                    "Celebrate Thinh Le's birthday",
                    180,
                )
            });
        }
        rows.push(r(
            "g:spring",
            "SPRING TRIP 2027",
            Some(34),
            0,
            "linh",
            "Today (11/12) is the birthday of",
            if third { 300 } else { 240 },
        ));
        rows.push(Row {
            own_picture: Some(7),
            label: Some("#2dc26b"),
            ..r(
                "u:john",
                "John Smith",
                None,
                0,
                "john",
                "Nguyen Phat: I think so",
                if third { 780 } else { 720 },
            )
        });
        if third {
            rows.push(Row {
                own_picture: Some(5),
                ..r(
                    "u:phuc",
                    "Phucnguyen",
                    None,
                    0,
                    "phuc",
                    "[File] Photos_from_the_trip.zip",
                    840,
                )
            });
            rows.push(Row {
                own_picture: Some(2),
                ..r(
                    "u:thien",
                    "Nhat Thien",
                    None,
                    0,
                    "me",
                    "Dr, go to work now",
                    960,
                )
            });
        }
        if third {
            rows.retain(|r| r.id != "g:lunch");
        }
        rows
    }

    /// The signed-in account and the chat list shared by the three reference screens.
    #[expect(clippy::too_many_lines, reason = "one literal per sample")]
    fn ref_shell(core: &mut ModelCore, third: bool, opened: &str) {
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: me(),
            display_name: "Minh Khoa".into(),
            phone: None,
            avatar_url: Some(avatar_url(5)),
        }));
        core.apply(ClientEvent::Connection(
            zalor_model::ConnectionState::Online,
        ));
        let now = chrono::Local::now().timestamp_millis();
        let people = [
            ("duyen", "Duyen", 1),
            ("thao", "Thanh Thao", 2),
            ("hoang", "Hoang Duc", 0),
            ("bao", "Tran Bao", 0),
            ("phuc", "Phucnguyen", 5),
            ("huong", "Huong", 3),
            ("khanh", "Khanh Linh", 4),
            ("khac", "Tuan Khac", 6),
            ("law", "Huni", 7),
            ("linh", "Linh", 2),
            ("thinh", "Thinh Le", 3),
            ("john", "Nguyen Phat", 7),
        ];
        core.apply(ClientEvent::ProfilesLoaded(
            people
                .iter()
                .map(|(id, n, pic)| person(id, n, *pic))
                .collect(),
        ));
        let mut list = Vec::new();
        let mut labelled: Vec<(String, ConvId)> = Vec::new();
        let mut mutes = Vec::new();
        for (i, row) in ref_rows(third).iter().enumerate() {
            let kind = match row.group {
                Some(member_count) => ConversationKind::Group { member_count },
                None => ConversationKind::Direct {
                    peer: UserId::new(row.sender),
                },
            };
            let mut c = Conversation::new(ConvId::new(row.id), kind, row.name);
            c.unread = if row.id == opened { 0 } else { row.unread };
            c.avatar_url = row.own_picture.map(avatar_url);
            // Keep "N hours" labels on the same calendar day, whatever the time of day.
            let midnight = chrono::Local::now()
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .and_then(|d| d.and_local_timezone(chrono::Local).earliest())
                .map_or(0, |d| d.timestamp_millis());
            let ago = row.mins.min(((now - midnight) / 60_000 - 1).max(1));
            let at = Timestamp(now - ago * 60_000);
            c.last_activity = at;
            c.last_message = Some(Preview {
                sender: UserId::new(row.sender),
                text: row.preview.to_owned(),
                ts: at,
            });
            if row.group.is_some() && row.own_picture.is_none() {
                c.top_members = (0..3)
                    .map(|k| TopMember {
                        user_id: UserId::new(format!("tm{i}{k}")),
                        name: format!("Member {k}"),
                        avatar_url: Some(avatar_url(i + k)),
                    })
                    .collect();
            }
            if let Some(color) = row.label {
                labelled.push((color.to_owned(), c.id.clone()));
            }
            if row.muted {
                mutes.push(zalor_model::list_actions::MuteEntry {
                    conv: c.id.clone(),
                    until_ms: i64::MAX / 2,
                });
            }
            list.push(c);
        }
        let mkt_at = list
            .iter()
            .find(|c| c.id.as_str() == "g:mkt")
            .map_or(Timestamp(now), |c| c.last_activity);
        core.apply(ClientEvent::ConversationsLoaded(list));
        // A live message that mentions everyone gives "Market watch" its "@" marker.
        core.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("g:mkt"),
            message: msg(
                900,
                "khanh",
                mkt_at,
                mentions(
                    "@All ALL NEWS FROM THE MARKET TODAY AND TOMORROW",
                    &[("-1", "@All")],
                    None,
                ),
            ),
        });
        let mut labels: Vec<zalor_model::list_actions::Label> = Vec::new();
        for (color, conv) in labelled {
            if let Some(l) = labels.iter_mut().find(|l| l.color == color) {
                l.conversations.push(conv);
            } else {
                let n = i64::try_from(labels.len()).unwrap_or(0);
                labels.push(zalor_model::list_actions::Label {
                    id: n + 1,
                    text: format!("Label {}", n + 1),
                    color,
                    offset: n,
                    conversations: vec![conv],
                    ..Default::default()
                });
            }
        }
        core.apply(ClientEvent::List(
            zalor_model::list_actions::ListEvent::LabelsLoaded { labels, version: 1 },
        ));
        core.apply(ClientEvent::List(
            zalor_model::list_actions::ListEvent::MutesLoaded(mutes),
        ));
    }

    /// A 160 px stand-in photo: a gradient with a soft lighter blob.
    fn photo_png(a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(160, 160, |x, y| {
            let t = (x + y) as f32 / 318.0;
            let (dx, dy) = (x as f32 - 90.0, y as f32 - 70.0);
            let glow = (1.0 - (dx * dx + dy * dy).sqrt() / 70.0).max(0.0) * 0.45;
            let mix = |i: usize| {
                let v = f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t;
                (v + (255.0 - v) * glow) as u8
            };
            image::Rgba([mix(0), mix(1), mix(2), 255])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png)
            .expect("encode a PNG");
        out.into_inner()
    }

    /// A shared photo or video message of the group.
    fn shared_thumb(n: usize, video: bool, at: Timestamp) -> IncomingMessage {
        const HUES: [([u8; 3], [u8; 3]); 6] = [
            ([240, 170, 170], [180, 90, 100]),
            ([200, 215, 235], [90, 110, 150]),
            ([90, 170, 110], [30, 90, 60]),
            ([60, 70, 80], [10, 15, 20]),
            ([225, 225, 225], [150, 150, 160]),
            ([235, 215, 170], [150, 120, 70]),
        ];
        let (a, b) = HUES[n % HUES.len()];
        let url = format!("https://cdn.test/shared{n}.png");
        PICTURES.with(|p| p.borrow_mut().insert(url.clone(), photo_png(a, b)));
        let kind = if video {
            AttachmentKind::Video {
                width: 160,
                height: 160,
            }
        } else {
            AttachmentKind::Image {
                width: 160,
                height: 160,
            }
        };
        msg(
            200 + n,
            "phuc",
            at,
            MessageBody::Attachment(Attachment {
                kind,
                url: Some(url.clone()),
                thumb_url: Some(url.clone()),
                full_url: Some(url),
                ..Attachment::default()
            }),
        )
    }

    /// A text with `@name` mentions of `who` (uid, `@name`) and an optional reply quote.
    fn mentions(text: &str, who: &[(&str, &str)], quote: Option<(&str, &str)>) -> MessageBody {
        let mut found = Vec::new();
        for (uid, name) in who {
            if let Some(at) = text.find(name) {
                found.push(zalor_model::Mention {
                    uid: (*uid).to_owned(),
                    pos: u32::try_from(text[..at].encode_utf16().count()).unwrap_or(0),
                    len: u32::try_from(name.encode_utf16().count()).unwrap_or(0),
                    kind: if *uid == "-1" {
                        zalor_model::MentionKind::All
                    } else {
                        zalor_model::MentionKind::User
                    },
                });
            }
        }
        MessageBody::RichText(zalor_model::RichText {
            quick_replies: Vec::new(),
            text: text.into(),
            styles: Vec::new(),
            mentions: found,
            quote: quote.map(|(sender, quoted)| zalor_model::ReplyQuote {
                sender: Some(UserId::new(sender)),
                msg: None,
                text: quoted.into(),
                thumb_url: None,
            }),
            urgency: None,
        })
    }

    /// Picture 1: a group with replies, reactions, a highlighted message and the full panel.
    #[expect(clippy::too_many_lines, reason = "one literal per sample message")]
    pub(super) fn ref_one() -> Shell {
        let mut shell = Shell::with_mutes(
            |core| {
                ref_shell(core, false, "g:hike");
                open(core, "g:hike");
                let base = day_at(0, 11, 17);
                let first =
                    "@Hoang Duc as for asking if he has a licence yet, the answer is he can ride";
                let long = "I ride fine bro, and I ride well to the places I like. The result is even easier than driving a van";
                let mut m1 = msg(
                    1,
                    "thao",
                    ts(base, 0),
                    mentions(
                        first,
                        &[("hoang", "@Hoang Duc")],
                        Some(("hoang", "m giggling at me, right Chien")),
                    ),
                );
                m1.reactions.add("\u{1f606}", &UserId::new("duyen"), 1);
                let mut m3 = msg(
                    3,
                    "duyen",
                    ts(base, 1),
                    MessageBody::Text(
                        "sis, I will get there and back to this place, you see".into(),
                    ),
                );
                m3.reactions.add("\u{1f606}", &UserId::new("thao"), 1);
                let mut m4 = msg(4, "hoang", ts(base, 4), MessageBody::Text(long.into()));
                m4.reactions.add("\u{1f606}", &UserId::new("duyen"), 1);
                let mut messages = vec![
                    m1,
                    msg(
                        2,
                        "duyen",
                        ts(base, 1),
                        mentions(
                            "@Thanh Thao no worries",
                            &[("thao", "@Thanh Thao")],
                            Some(("thao", first)),
                        ),
                    ),
                    m3,
                    m4,
                    msg(
                        5,
                        "duyen",
                        ts(base, 5),
                        mentions(
                            "@Hoang Duc magic trick",
                            &[("hoang", "@Hoang Duc")],
                            Some(("hoang", long)),
                        ),
                    ),
                ];
                let older = day_at(3, 9, 0);
                for i in 0..8_usize {
                    messages.push(shared_thumb(
                        i,
                        i == 2 || i == 3,
                        ts(older, i64::try_from(i).unwrap_or(0)),
                    ));
                }
                core.apply(ClientEvent::HistoryLoaded {
                    conv: ConvId::new("g:hike"),
                    messages,
                    has_older: false,
                });
                // "Hoang Duc" owns the group, and the group marks its owner's messages.
                core.apply(ClientEvent::GroupMembersLoaded {
                    conv: ConvId::new("g:hike"),
                    members: zalor_model::GroupMembers {
                        members: ["hoang", "thao", "duyen"]
                            .iter()
                            .map(|u| UserId::new(*u))
                            .collect(),
                        admins: Vec::new(),
                        owner: Some(UserId::new("hoang")),
                    },
                    profiles: Vec::new(),
                });
                core.apply(ClientEvent::GroupAdmin(
                    zalor_model::group_admin::AdminEvent::Loaded {
                        conv: ConvId::new("g:hike"),
                        description: String::new(),
                        settings: zalor_model::group_admin::GroupSettings {
                            sign_admin_msg: true,
                            ..Default::default()
                        },
                        link: None,
                        pending: Vec::new(),
                        blocked: Vec::new(),
                        profiles: Vec::new(),
                    },
                ));
                core.apply(ClientEvent::PinsLoaded {
                    conv: ConvId::new("g:hike"),
                    pins: vec![PinnedMessage {
                        msg: MsgId::new("s1"),
                        sender: UserId::new("hoang"),
                        sender_name: "Hoang Duc".into(),
                        preview: "[Link] https://maps.example.org/JcJzJYjVL5jNR1mJA".into(),
                        ts: ts(base, -600),
                        pinned_at: ts(base, -500),
                        pinned_by: None,
                    }],
                });
            },
            &["g:mkt", "g:stock"],
        );
        shell.settle();
        shell.idle(3.0);
        shell
    }

    /// Picture 2: nothing open, the welcome carousel.
    pub(super) fn ref_two() -> Shell {
        let mut shell = Shell::with_mutes(|core| ref_shell(core, false, ""), &["g:mkt", "g:stock"]);
        // The third dot, as in the reference.
        shell.click_at(Pos2::new(1154.5, 764.5));
        shell.settle();
        shell.idle(3.0);
        shell
    }

    /// Picture 3: a freshly created group with join notices and empty shared sections.
    pub(super) fn ref_three() -> Shell {
        let mut shell = Shell::with_mutes(
            |core| {
                ref_shell(core, true, "g:spring");
                open(core, "g:spring");
                let names = [
                    ("joy", "Thy Nguyen", "joined the group"),
                    (
                        "tt",
                        "Truong Phuoc Nguyen",
                        "was added to the group by Truc Nhi",
                    ),
                    ("kim", "Nguyen Ngoc Kim Anh", "joined the group"),
                    ("saa", "Saa Li", "joined the group"),
                    ("vo", "Vo Hoang Thien Anh", "joined the group"),
                    ("thu", "Thu Tran", "joined the group"),
                    ("tam", "Tran Nguyen Thanh Tam", "joined the group"),
                    ("dung", "Dung Le", "joined the group"),
                    ("mai", "Mai Anh", "joined the group"),
                    ("khoi", "Khoi Vo", "joined the group"),
                    ("a1", "Ngoc Bich", "joined the group"),
                    ("a2", "Hai Yen", "joined the group"),
                    ("a3", "Quoc Bao", "joined the group"),
                    ("a4", "Lan Chi", "joined the group"),
                    ("a5", "Minh Triet", "joined the group"),
                ];
                let mut profiles = Vec::new();
                let mut messages = vec![msg(
                    0,
                    "me",
                    ts(day_at(12, 9, 3), 0),
                    MessageBody::Notice("You joined the group".into()),
                )];
                for (i, (id, name, what)) in names.iter().enumerate() {
                    profiles.push(person(id, name, i + 1));
                    let (day, hour, minute) = match i {
                        0..=3 => (12, 9, 5 + u32::try_from(i).unwrap_or(0)),
                        4 => (11, 9, 13),
                        5 => (11, 9, 14),
                        _ => (11, 10, 23),
                    };
                    messages.push(msg(
                        1 + i,
                        id,
                        ts(day_at(day, hour, minute), 0),
                        MessageBody::Notice(format!("{name} {what}")),
                    ));
                }
                let mut roster: Vec<UserId> =
                    names.iter().map(|(id, _, _)| UserId::new(*id)).collect();
                roster.push(me());
                roster.extend((0..26).map(|i| UserId::new(format!("extra{i}"))));
                core.apply(ClientEvent::GroupMembersLoaded {
                    conv: ConvId::new("g:spring"),
                    members: zalor_model::GroupMembers {
                        members: roster,
                        admins: Vec::new(),
                        owner: None,
                    },
                    profiles,
                });
                core.apply(ClientEvent::HistoryLoaded {
                    conv: ConvId::new("g:spring"),
                    messages,
                    has_older: false,
                });
            },
            &["g:mkt", "g:stock"],
        );
        // The list is scrolled to its middle in the reference.
        shell.scroll_at(Pos2::new(240.0, 500.0), -161.0);
        // The log shows its top: the group intro.
        shell.scroll_at(Pos2::new(994.0, 400.0), 3000.0);
        shell.frame(vec![egui::Event::PointerGone]);
        shell.settle();
        shell.idle(3.0);
        shell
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
/// unencrypted, one line says so.
#[test]
fn copying_out_of_an_encrypted_chat_is_said() {
    let pin = format!(
        "{} {}",
        crate::icons::PUSH_PIN,
        crate::i18n::t("msg.pin")
    );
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
        }
        if let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") {
            let file = std::path::Path::new(&dir).join(format!("e2ee-copy-{name}.png"));
            shell.canvas().save(&file);
        }
        assert!(shell.text_at(crate::i18n::t(line)).is_some(), "{name}");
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

/// The encryption notices and marks, at desktop and phone size.
#[test]
fn snapshot_e2ee_trust() {
    let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).expect("create the snapshot folder");
    for (size, device) in [([1200, 900], "desktop"), ([390, 780], "phone")] {
        for (name, row, make) in [
            (
                "key",
                "Weekend hiking club",
                shell::trust_key as fn([usize; 2]) -> shell::Shell,
            ),
            ("off", "Dang Quan", shell::trust_off),
        ] {
            let mut shell = make(size);
            // A phone starts on the chat list.
            if device == "phone" {
                shell.click_text(row);
                shell.frames(6);
            }
            shell
                .canvas()
                .save(&dir.join(format!("e2ee-{name}-{device}.png")));
        }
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
