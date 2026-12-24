//! Place and live-location cards, their dialog and a chat's list of them at the five sizes,
//! light and dark. The checks always run; `ZALOR_SNAPSHOT_DIR` also writes the PNGs, in
//! English, or in Vietnamese with `ZALOR_SNAPSHOT_LANG=vi` (run this module alone then: the
//! language is process-wide).

use egui::{Pos2, Rect, Theme, vec2};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, Live, Location,
    MessageBody, MsgId, Profile, Reactions, State, Timestamp, UserId,
};

use super::{Canvas, Textures, render_with};

fn conv() -> ConvId {
    ConvId::new("g1")
}

fn state() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv(),
        ConversationKind::Group { member_count: 3 },
        "Weekend hiking club",
    )]));
    state.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("lan"),
        display_name: "Lan Pham".into(),
        avatar_url: None,
    }]));
    let at = chrono::Local::now().timestamp_millis() - 3_600_000;
    let place = |label: &str, address: &str, live: Option<Live>| {
        MessageBody::Location(Location {
            lat: "21.028511".into(),
            lng: "105.854223".into(),
            label: label.into(),
            address: address.into(),
            live,
            ..Location::default()
        })
    };
    let bodies = [
        place(
            &"A very long place name ".repeat(5),
            &"Long street ".repeat(25),
            None,
        ),
        MessageBody::Location(Location {
            label: "Unreadable".into(),
            ..Location::default()
        }),
        place(
            "Hoàn Kiếm Lake",
            "Đinh Tiên Hoàng, Hàng Trống, Hoàn Kiếm, Hà Nội",
            None,
        ),
        place("", "", Some(Live::default())),
        place(
            "",
            "",
            Some(Live {
                ended_at: Some(Timestamp(at + 600_000)),
                update_of: None,
            }),
        ),
    ];
    for (n, body) in bodies.into_iter().enumerate() {
        state.apply(ClientEvent::MessageReceived {
            conv: conv(),
            message: IncomingMessage {
                server_id: MsgId::new(format!("p{n}")),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(at + i64::try_from(n).unwrap() * 1000),
                body,
                reactions: Reactions::default(),
            },
        });
    }
    state
}

fn uid_of(state: &State, id: &str) -> u64 {
    state
        .messages(&conv())
        .and_then(|w| w.by_server_id(&MsgId::new(id)))
        .expect("a sample message")
        .uid
}

/// The info panel, scrolled to its end.
fn panel(state: &State, theme: Theme, size: [usize; 2]) -> Canvas {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    ctx.set_theme(theme);
    let mut panel = crate::info_panel::InfoPanel::default();
    let mut textures = Textures::default();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(size[0] as f32, size[1] as f32));
    let mut last = None;
    for _ in 0..30 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![
                egui::Event::PointerMoved(screen.center()),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -200.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            panel.show(ui, state, &conv());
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
    let mut canvas = Canvas::new(size, crate::theme::palette_of(theme == Theme::Dark).surface);
    canvas.draw(&primitives, &textures);
    canvas
}

#[test]
fn places_draw_at_every_size() {
    let dir = std::env::var_os("ZALOR_SNAPSHOT_DIR").map(std::path::PathBuf::from);
    let lang = std::env::var("ZALOR_SNAPSHOT_LANG").unwrap_or_else(|_| "en".into());
    if lang == "vi" {
        crate::i18n::set_language(crate::i18n::Lang::Vi);
    }
    let sizes: &[[usize; 2]] = if dir.is_some() {
        &[[320, 568], [360, 800], [800, 360], [768, 1024], [1280, 800]]
    } else {
        &[[320, 568]]
    };
    for theme in [Theme::Light, Theme::Dark] {
        for &size in sizes {
            let chat = render_with((state(), conv()), theme, size, None, |_| {});
            let ended = state();
            let uid = uid_of(&ended, "p4");
            let dialog = render_with((ended, conv()), theme, size, None, |ctx| {
                crate::place_ui::request(ctx, uid);
            });
            let near = state();
            let uid = uid_of(&near, "p0");
            let long = render_with((near, conv()), theme, size, None, |ctx| {
                crate::place_ui::request(ctx, uid);
            });
            let list = panel(&state(), theme, size);
            if let Some(dir) = &dir {
                std::fs::create_dir_all(dir).expect("create the snapshot folder");
                let t = if theme == Theme::Dark {
                    "dark"
                } else {
                    "light"
                };
                let [w, h] = size;
                for (name, canvas) in [
                    ("chat", chat),
                    ("dialog", dialog),
                    ("long", long),
                    ("panel", list),
                ] {
                    canvas.save(&dir.join(format!("{name}-{lang}-{t}-{w}x{h}.png")));
                }
            }
        }
    }
}
