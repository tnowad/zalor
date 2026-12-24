//! Pictures of the log in each look: density, accent and background, on a phone and a desktop.
//! The checks always run; `ZALOR_SNAPSHOT_DIR` also writes the PNGs.

use std::sync::Arc;

use egui::{Color32, Theme};
use zalor_model::{ClientEvent, ConvId, IncomingMessage, MessageBody, MsgId, State, UserId};

use super::{Canvas, render_with, sample_state};
use crate::look::{Accent, Backdrop, Density, LookPrefs};

fn render(state: (State, ConvId), theme: Theme, size: [usize; 2], look: &LookPrefs) -> Canvas {
    render_with(state, theme, size, None, |ctx| {
        crate::look::set(ctx, look, &Arc::default());
        crate::theme::use_accent(ctx, look.accent);
        if let Backdrop::Picture { path, .. } = &look.backdrop {
            let _ = crate::chat_bg::wait_picture(ctx, path);
        }
    })
}

/// The sample chat with a link sent with text, a long message and a theme change at its end.
fn extra_state() -> (State, ConvId) {
    let (mut state, conv) = sample_state();
    let at = state
        .messages(&conv)
        .and_then(|w| w.iter().last())
        .map_or(zalor_model::Timestamp(0), |m| m.ts);
    let mut n = 0;
    let mut msg = |sender: &str, body: MessageBody| {
        n += 1;
        ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: IncomingMessage {
                server_id: MsgId::new(format!("x{n}")),
                local_id: None,
                sender: UserId::new(sender),
                ts: zalor_model::Timestamp(at.0 + i64::from(n) * 1000),
                body,
                reactions: zalor_model::Reactions::default(),
            },
        }
    };
    let long = (1..=40)
        .map(|i| format!("{i}. Another thing to pack for the trip"))
        .collect::<Vec<_>>()
        .join("\n");
    let events = [
        msg("lan", MessageBody::Text(long)),
        msg(
            "lan",
            MessageBody::Unsupported {
                msg_type: "chat.sync.theme".into(),
            },
        ),
        msg("an", MessageBody::Text("ok".into())),
        msg("an", MessageBody::Text("see you".into())),
    ];
    for e in events {
        state.apply(e);
    }
    (state, conv)
}

fn save(canvas: &Canvas, name: &str) {
    if let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") {
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).expect("create the snapshot folder");
        canvas.save(&dir.join(format!("{name}.png")));
    }
}

/// A picture with hard light and dark halves, the worst case for text on it.
fn picture(name: &str) -> std::path::PathBuf {
    let path =
        std::env::temp_dir().join(format!("zalor-look-test-{name}-{}.png", std::process::id()));
    image::RgbImage::from_fn(64, 64, |x, y| {
        if (x / 8 + y / 8) % 2 == 0 {
            image::Rgb([250, 240, 220])
        } else {
            image::Rgb([20, 30, 60])
        }
    })
    .save(&path)
    .expect("write a picture");
    path
}

#[test]
fn snapshot_looks() {
    let picture = picture("log");
    let looks = [
        ("compact", LookPrefs::default()),
        (
            "comfortable",
            LookPrefs {
                density: Density::Comfortable,
                ..LookPrefs::default()
            },
        ),
        (
            "gradient-teal",
            LookPrefs {
                accent: Accent::Teal,
                backdrop: Backdrop::Gradient(0),
                ..LookPrefs::default()
            },
        ),
        (
            "waves-rose",
            LookPrefs {
                accent: Accent::Rose,
                backdrop: Backdrop::Pattern(2),
                ..LookPrefs::default()
            },
        ),
        (
            "dots-purple",
            LookPrefs {
                accent: Accent::Purple,
                backdrop: Backdrop::Pattern(0),
                ..LookPrefs::default()
            },
        ),
        (
            "picture",
            LookPrefs {
                backdrop: Backdrop::Picture {
                    path: picture.to_str().expect("a UTF-8 path").to_owned(),
                    dim: 40,
                },
                ..LookPrefs::default()
            },
        ),
    ];
    // All of it is for looking at; the check alone needs one small picture of each.
    let all = std::env::var_os("ZALOR_SNAPSHOT_DIR").is_some();
    let themes: &[Theme] = if all {
        &[Theme::Light, Theme::Dark]
    } else {
        &[Theme::Light]
    };
    let devices: &[(&str, [usize; 2])] = if all {
        &[("phone", [360, 800]), ("desktop", [1280, 800])]
    } else {
        &[("small", [320, 480])]
    };
    for &theme in themes {
        for (name, look) in &looks {
            for &(device, size) in devices {
                let t = if theme == Theme::Dark {
                    "dark"
                } else {
                    "light"
                };
                let canvas = render(sample_state(), theme, size, look);
                if look.backdrop != Backdrop::Default {
                    let plain = render(sample_state(), theme, size, &LookPrefs::default());
                    assert!(edge(&canvas) != edge(&plain), "{name} is painted");
                }
                save(&canvas, &format!("{name}-chat-{t}-{device}"));
                if all {
                    let canvas = render(extra_state(), theme, size, look);
                    save(&canvas, &format!("{name}-end-{t}-{device}"));
                }
            }
        }
    }
    let _ = std::fs::remove_file(picture);
}

/// The log's left margin, where only the background is.
fn edge(canvas: &Canvas) -> Vec<Color32> {
    (100..400)
        .flat_map(|y| (0..8).map(move |x| (x, y)))
        .map(|(x, y)| canvas.pixel(x, y))
        .collect()
}

/// The "Chat background" dialog on a small window, a phone held sideways and a desktop.
#[test]
fn the_background_dialog_fits_every_screen() {
    let picture = picture("dialog");
    let all = std::env::var_os("ZALOR_SNAPSHOT_DIR").is_some();
    for theme in [Theme::Light, Theme::Dark] {
        for (device, size) in [
            ("small", [320, 568]),
            ("sideways", [800, 360]),
            ("desktop", [1280, 800]),
        ] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            ctx.set_theme(theme);
            let mut prefs = crate::app_prefs::AppPrefs::default();
            prefs.look.backdrop = Backdrop::Picture {
                path: picture.to_str().expect("a UTF-8 path").to_owned(),
                dim: 40,
            };
            crate::backdrop_ui::request(&ctx, Some(ConvId::new("g1")));
            let screen = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0] as f32, size[1] as f32),
            );
            if let Backdrop::Picture { path, .. } = &prefs.look.backdrop {
                let _ = crate::chat_bg::wait_picture(&ctx, path);
            }
            let mut textures = super::Textures::default();
            let mut shapes = Vec::new();
            for _ in 0..6 {
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    crate::backdrop_ui::show(ui.ctx(), &mut prefs);
                });
                textures.apply(
                    out.textures_delta
                        .set
                        .iter()
                        .map(|(id, ds)| (id, ds.as_slice())),
                );
                out.textures_delta.clear();
                shapes = out.shapes;
            }
            // Nothing was chosen by drawing it.
            assert!(prefs.chat_backdrops.is_empty());
            let done = shapes.iter().find_map(|s| text_rect(&s.shape, "Done"));
            assert!(done.is_some_and(|r| screen.contains_rect(r)), "{device}");
            if all {
                let mut canvas =
                    Canvas::new(size, crate::theme::palette_of(theme == Theme::Dark).chat_bg);
                canvas.draw(&ctx.tessellate(shapes, 1.0), &textures);
                let t = if theme == Theme::Dark {
                    "dark"
                } else {
                    "light"
                };
                save(&canvas, &format!("dialog-{t}-{device}"));
            }
        }
    }
    let _ = std::fs::remove_file(picture);
}

fn text_rect(shape: &egui::Shape, want: &str) -> Option<egui::Rect> {
    match shape {
        egui::Shape::Text(t) if t.galley.text() == want => {
            Some(t.galley.rect.translate(t.pos.to_vec2()))
        }
        egui::Shape::Vec(v) => v.iter().find_map(|s| text_rect(s, want)),
        _ => None,
    }
}
