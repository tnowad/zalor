mod agenda;
mod catch_up;
mod diagnostics_flow;
mod gallery_scenes;
mod large_text;
mod organise;
mod reference;
pub(super) use reference::{ref_one, ref_three, ref_two};
mod readme;
mod scenes;
pub(super) use scenes::{
    SetupView, account, add_members, cloud, contacts, direct, e2ee_setup, emoji, emoji_inline,
    emoji_recent, empty, encrypted_hint, group, login, manage_group, members, message_hover,
    message_menu, name_card, panel_bottom, poll_card, poll_card_vi, poll_create,
    poll_create_advanced, poll_create_advanced_vi, poll_create_filled, poll_details, poll_panel,
    polls, rich, settings, stickers, stickers_filled, storage, trust_key, trust_off, viewer,
};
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

thread_local! {
    /// Pictures by URL, served to the UI's fetches by [`Shell::settle`].
    static PICTURES: std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>> =
        std::cell::RefCell::default();
}

pub(super) const SIZE: [usize; 2] = [1916, 931];

/// A screen drawn on its own.
type Screen = Box<dyn FnMut(&mut egui::Ui)>;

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
    pub(super) model: SharedModel,
    /// Drawn instead of the app: a screen it shows only in a state a test cannot bring it to.
    instead: Option<Screen>,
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
            instead: None,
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
        let instead = &mut self.instead;
        let mut out = self.ctx.run_ui(raw, |ui| match instead {
            Some(draw) => draw(ui),
            None => app.draw(ui),
        });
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

    /// Whether `want` is painted with all of it inside the window and its clip.
    pub(super) fn whole_text(&self, want: &str) -> Option<bool> {
        fn walk(shape: &egui::Shape, want: &str) -> Option<(bool, Rect)> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == want => {
                    Some((t.galley.elided, t.galley.rect.translate(t.pos.to_vec2())))
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
                _ => None,
            }
        }
        let window =
            Rect::from_min_size(Pos2::ZERO, vec2(self.size[0] as f32, self.size[1] as f32));
        let (shapes, _) = self.last.as_ref()?;
        shapes.iter().find_map(|s| {
            let (elided, at) = walk(&s.shape, want)?;
            let seen = s.clip_rect.intersect(window).expand(1.0);
            Some(!elided && seen.contains_rect(at))
        })
    }

    pub(super) fn set_dark(&mut self, dark: bool) {
        self.ctx.set_theme(if dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        self.frames(6);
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

    pub(super) fn security_notice(&self, conv: &str) -> Option<zalor_model::e2ee::SecurityNotice> {
        self.model
            .lock()
            .state()
            .security_notice(&ConvId::new(conv))
            .cloned()
    }

    /// Turns the wheel over the lower right of the window, where a page scrolls.
    pub(super) fn scroll_down(&mut self, by: f32) {
        let at = Pos2::new(self.size[0] as f32 * 0.7, self.size[1] as f32 * 0.7);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -by),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(at), wheel]);
        self.frames(20);
    }

    pub(super) fn open_privacy_page(&mut self) {
        self.app
            .set_dialog(Some(Dialog::Settings(crate::dialogs::Page::Privacy)));
        self.frames(30);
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
    core.apply(ClientEvent::E2eeListed {
        peers: true,
        groups: true,
    });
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
            picture: None,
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
