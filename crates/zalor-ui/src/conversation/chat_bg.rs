//! What is behind the messages: the user's colour, gradient, pattern or picture for all chats or
//! one ([`crate::look::Backdrop`]), and otherwise "Use avatar as background" (Settings; Zalo PC
//! `STR_USER_AVATAR_AS_BACKGROUND`, `useChatBg`, off by default): a soft copy of the
//! conversation's picture, for groups and friends, in the light theme only.
//!
//! The colours and patterns are zalor's own, drawn in code, and light enough (dark enough in the
//! dark theme) for the log's text to read on them. A picture cannot be trusted so: what is
//! written straight on it gets a chat-coloured backing ([`backing`]).

use egui::{
    Color32, Context, CornerRadius, Id, Painter, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2,
};
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use std::sync::{Arc, Mutex, mpsc::Receiver, mpsc::TryRecvError};
use zalor_model::{ConvId, Conversation, SpecialChat, State};

use crate::look::Backdrop;
use crate::{avatar, media};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Plain colours: `[light, dark]`.
pub(crate) const COLOURS: [[Color32; 2]; 6] = [
    [rgb(0xf1_ebe0), rgb(0x1d_1a15)],
    [rgb(0xe2_f0e9), rgb(0x13_201b)],
    [rgb(0xe2_edf8), rgb(0x12_1c27)],
    [rgb(0xf7_e8ec), rgb(0x22_1619)],
    [rgb(0xec_e8f6), rgb(0x1a_1727)],
    [rgb(0xee_eee6), rgb(0x0b_0d0f)],
];

/// Gradients from the top to the bottom: `[light top, light bottom, dark top, dark bottom]`.
pub(crate) const GRADIENTS: [[Color32; 4]; 4] = [
    [
        rgb(0xfb_e8dc),
        rgb(0xf3_e3f0),
        rgb(0x2a_1c17),
        rgb(0x22_1726),
    ],
    [
        rgb(0xdd_ecfb),
        rgb(0xdf_f3ea),
        rgb(0x10_1d2c),
        rgb(0x0f_231e),
    ],
    [
        rgb(0xec_e6fa),
        rgb(0xdf_ecfa),
        rgb(0x1e_1830),
        rgb(0x11_1d2b),
    ],
    [
        rgb(0xe2_f2e0),
        rgb(0xf5_efdc),
        rgb(0x14_2317),
        rgb(0x23_1f12),
    ],
];

/// Quiet patterns over the theme's chat colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Motif {
    Dots,
    Grid,
    Waves,
    Stripes,
}

pub(crate) const PATTERNS: [Motif; 4] = [Motif::Dots, Motif::Grid, Motif::Waves, Motif::Stripes];

/// The lines and dots of a pattern, over the chat colour.
pub(crate) fn ink(dark: bool) -> Color32 {
    if dark {
        Color32::from_white_alpha(10)
    } else {
        Color32::from_black_alpha(12)
    }
}

/// Paints `backdrop` over `area`. A picture is left to [`paint`], which can load it; here it
/// shows the chat colour.
pub(crate) fn fill(painter: &Painter, area: Rect, corner: u8, backdrop: &Backdrop, dark: bool) {
    let base = crate::theme::palette_of(dark).chat_bg;
    let corner = CornerRadius::same(corner);
    let theme = usize::from(dark);
    match backdrop {
        Backdrop::Default | Backdrop::Picture { .. } => {
            painter.rect_filled(area, corner, base);
        }
        Backdrop::Colour(i) => {
            let colour = COLOURS.get(usize::from(*i)).map_or(base, |c| c[theme]);
            painter.rect_filled(area, corner, colour);
        }
        Backdrop::Gradient(i) => match GRADIENTS.get(usize::from(*i)) {
            Some(g) => gradient(painter, area, g[2 * theme], g[2 * theme + 1]),
            None => {
                painter.rect_filled(area, corner, base);
            }
        },
        Backdrop::Pattern(i) => {
            painter.rect_filled(area, corner, base);
            if let Some(motif) = PATTERNS.get(usize::from(*i)) {
                pattern(&painter.with_clip_rect(area), area, *motif, ink(dark));
            }
        }
    }
}

fn gradient(painter: &Painter, area: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    for (pos, color) in [
        (area.left_top(), top),
        (area.right_top(), top),
        (area.left_bottom(), bottom),
        (area.right_bottom(), bottom),
    ] {
        mesh.colored_vertex(pos, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(Shape::mesh(mesh));
}

/// The distance between a pattern's repeats.
const STEP: f32 = 28.0;

fn pattern(painter: &Painter, area: Rect, motif: Motif, ink: Color32) {
    let stroke = Stroke::new(1.0, ink);
    let across = |from: f32, to: f32, step: f32| {
        std::iter::successors(Some(from), move |v| Some(v + step)).take_while(move |v| *v < to)
    };
    match motif {
        Motif::Dots => {
            for (row, y) in across(area.min.y + STEP / 2.0, area.max.y, STEP).enumerate() {
                let shift = if row % 2 == 0 { 0.0 } else { STEP / 2.0 };
                for x in across(area.min.x + STEP / 4.0 + shift, area.max.x, STEP) {
                    painter.circle_filled(pos2(x, y), 2.0, ink);
                }
            }
        }
        Motif::Grid => {
            for x in across(area.min.x + STEP / 2.0, area.max.x, STEP) {
                painter.vline(x, area.y_range(), stroke);
            }
            for y in across(area.min.y + STEP / 2.0, area.max.y, STEP) {
                painter.hline(area.x_range(), y, stroke);
            }
        }
        Motif::Waves => {
            for y in across(area.min.y + STEP / 2.0, area.max.y, STEP) {
                let points: Vec<Pos2> = across(area.min.x, area.max.x + 8.0, 8.0)
                    .map(|x| pos2(x, y + 5.0 * ((x - area.min.x) / 18.0).sin()))
                    .collect();
                painter.line(points, stroke);
            }
        }
        Motif::Stripes => {
            let h = area.height();
            for x in across(area.min.x - h, area.max.x, STEP) {
                painter.line_segment([pos2(x, area.max.y), pos2(x + h, area.min.y)], stroke);
            }
        }
    }
}

fn id() -> Id {
    Id::unique("zalor-avatar-background")
}

fn picture_id() -> Id {
    Id::unique("zalor-backdrop-picture-shown")
}

/// The avatar setting, handed in by the app each frame.
pub(crate) fn set(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(id(), on));
}

fn on(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(id())).unwrap_or(false)
}

/// Gives `rect` the chat colour when a picture is behind the log, so that what is written there
/// reads. Nothing to do on the drawn backgrounds.
pub(crate) fn backing(ctx: &Context, painter: &Painter, rect: Rect, corner: u8) {
    if ctx.data(|d| d.get_temp(picture_id())).unwrap_or(false) {
        let fill = crate::theme::palette_of(ctx.global_style().visuals.dark_mode).chat_bg;
        painter.rect_filled(rect, CornerRadius::same(corner), fill);
    }
}

/// The picture to put behind `c`, if it gets one.
fn picture(c: &Conversation) -> Option<&str> {
    let friend_or_group = c.is_group() || (!c.stranger && c.special == SpecialChat::None);
    c.avatar_url
        .as_deref()
        .filter(|url| friend_or_group && !avatar::is_default_url(url))
}

/// Paints the background of `conv` over the whole of `ui`, before the messages.
pub(crate) fn paint(ui: &Ui, state: &State, conv: &ConvId) {
    let backdrop = crate::look::backdrop_of(ui.ctx(), conv.as_str());
    let dark = ui.visuals().dark_mode;
    let area = ui.max_rect();
    let mut shown = false;
    match &backdrop {
        Backdrop::Default => paint_avatar(ui, state, conv),
        Backdrop::Picture { path, dim } => {
            if let Picture::Ready(texture) = own_picture(ui.ctx(), path) {
                cover(&ui.painter().with_clip_rect(area), area, &texture);
                let dim = f32::from((*dim).min(crate::look::MAX_DIM)) / 100.0;
                let veil = crate::theme::palette_of(dark).chat_bg.gamma_multiply(dim);
                ui.painter().rect_filled(area, 0.0, veil);
                shown = true;
            }
        }
        drawn => fill(ui.painter(), area, 0, drawn, dark),
    }
    ui.data_mut(|d| d.insert_temp(picture_id(), shown));
}

/// Draws `texture` over `area`, cropped to its shape.
pub(crate) fn cover(painter: &Painter, area: Rect, texture: &egui::TextureHandle) {
    let size = texture.size_vec2();
    let scale = (area.width() / size.x).max(area.height() / size.y);
    let part = vec2(
        area.width() / scale / size.x,
        area.height() / scale / size.y,
    );
    let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
    painter.image(texture.id(), area, uv, crate::tokens::overlay::UNTINTED);
}

/// The longest side a background picture is kept at.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
const MAX_SIDE: u32 = 2048;

/// Pictures kept decoded: the chats one goes back and forth between.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
const KEPT: usize = 3;

/// The most memory a background picture may take while it is decoded.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
const MAX_DECODED: u64 = 256 << 20;

/// A background picture of the user's own.
#[cfg_attr(
    any(target_arch = "wasm32", target_os = "android"),
    expect(dead_code, reason = "no picture can be chosen there")
)]
pub(crate) enum Picture {
    /// Still being decoded, on a thread of its own.
    Loading,
    /// Missing, not a picture, or too large.
    Unreadable,
    Ready(egui::TextureHandle),
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
#[derive(Clone)]
enum Slot {
    Loading(Arc<Mutex<Receiver<Option<egui::ColorImage>>>>),
    Done(Option<egui::TextureHandle>),
}

/// The pictures read so far, the oldest first.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
type Loaded = Vec<(String, Slot)>;

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn cache_id() -> Id {
    Id::unique("zalor-backdrop-textures")
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn keep(ctx: &Context, path: &str, slot: Slot) {
    ctx.data_mut(|d| {
        let loaded = d.get_temp_mut_or_default::<Loaded>(cache_id());
        if let Some(found) = loaded.iter_mut().find(|(p, _)| p == path) {
            found.1 = slot;
            return;
        }
        if loaded.len() >= KEPT {
            loaded.remove(0);
        }
        loaded.push((path.to_owned(), slot));
    });
}

/// Has the file at `path` read again when it is next shown: it was chosen anew.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) fn forget(ctx: &Context, path: &str) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Loaded>(cache_id())
            .retain(|(p, _)| p != path);
    });
}

/// The picture file at `path`, read and decoded off the UI thread, once.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) fn own_picture(ctx: &Context, path: &str) -> Picture {
    let found = ctx.data(|d| {
        d.get_temp::<Loaded>(cache_id())
            .and_then(|l| l.into_iter().find(|(p, _)| p == path))
    });
    let slot = found.map_or_else(
        || {
            let (tx, rx) = std::sync::mpsc::channel();
            let (file, repaint) = (path.to_owned(), ctx.clone());
            let spawned = std::thread::Builder::new()
                .name("zalor-backdrop".into())
                .spawn(move || {
                    let _ = tx.send(decode(&file));
                    repaint.request_repaint();
                });
            // Without the thread the sender is gone, and the picture reads as unreadable.
            if spawned.is_err() {
                log::warn!("cannot decode the background picture");
            }
            let slot = Slot::Loading(Arc::new(Mutex::new(rx)));
            keep(ctx, path, slot.clone());
            slot
        },
        |(_, slot)| slot,
    );
    let decoded = match slot {
        Slot::Done(texture) => return texture.map_or(Picture::Unreadable, Picture::Ready),
        Slot::Loading(rx) => match rx.lock().map(|rx| rx.try_recv()) {
            Ok(Err(TryRecvError::Empty)) => return Picture::Loading,
            Ok(answer) => answer.ok().flatten(),
            Err(_) => None,
        },
    };
    finish(ctx, path, decoded)
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn finish(ctx: &Context, path: &str, decoded: Option<egui::ColorImage>) -> Picture {
    let texture = decoded.and_then(|image| {
        crate::texture::load(ctx, "chat-backdrop", image, egui::TextureOptions::LINEAR)
    });
    keep(ctx, path, Slot::Done(texture.clone()));
    texture.map_or(Picture::Unreadable, Picture::Ready)
}

/// Waits for the picture at `path`, so that a test does not depend on the decoder's thread.
#[cfg(all(test, not(any(target_arch = "wasm32", target_os = "android"))))]
pub(crate) fn wait_picture(ctx: &Context, path: &str) -> Picture {
    let _ = own_picture(ctx, path);
    let slot = ctx.data(|d| {
        d.get_temp::<Loaded>(cache_id())
            .and_then(|l| l.into_iter().find(|(p, _)| p == path))
    });
    match slot {
        Some((_, Slot::Loading(rx))) => {
            let decoded = rx.lock().unwrap().recv().ok().flatten();
            finish(ctx, path, decoded)
        }
        _ => own_picture(ctx, path),
    }
}

/// A phone's picker hands over a copy that does not last, and the web has no files.
#[cfg(any(target_arch = "wasm32", target_os = "android"))]
pub(crate) fn own_picture(_ctx: &Context, _path: &str) -> Picture {
    Picture::Unreadable
}

/// The picture upright (a phone's photo says how it was held) and no larger than [`MAX_SIDE`].
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn decode(path: &str) -> Option<egui::ColorImage> {
    use image::ImageDecoder as _;
    // A pipe or a device would never end.
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return None;
    }
    let mut reader = image::ImageReader::open(path)
        .and_then(image::ImageReader::with_guessed_format)
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > MAX_DECODED {
        return None;
    }
    let orientation = decoder.orientation().ok();
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    if picture.width().max(picture.height()) > MAX_SIDE {
        picture = picture.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    if let Some(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    let rgba = picture.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &rgba))
}

fn paint_avatar(ui: &Ui, state: &State, conv: &ConvId) {
    let high_contrast = crate::look::choices(ui.ctx()).high_contrast;
    if !on(ui.ctx()) || ui.visuals().dark_mode || high_contrast {
        return;
    }
    let Some(url) = state.conversation(conv).and_then(picture) else {
        return;
    };
    // The smallest size the server has: stretched over the view it is already soft.
    let Some(texture) = media::texture(ui, state, &avatar::thumb_url(url, 120.0)) else {
        return;
    };
    let area = ui.max_rect();
    let side = area.width().max(area.height());
    let square = Rect::from_center_size(area.center(), vec2(side, side));
    let painter = ui.painter().with_clip_rect(area);
    let uv = avatar::square_uv(texture.size_vec2());
    painter.image(texture.id(), square, uv, crate::tokens::overlay::UNTINTED);
    // A few faint shifted copies blur the edges the stretch leaves.
    let step = side / 24.0;
    for offset in [
        vec2(-step, 0.0),
        vec2(step, 0.0),
        vec2(0.0, -step),
        vec2(0.0, step),
        vec2(-step, -step),
        vec2(step, step),
    ] {
        painter.image(
            texture.id(),
            square.translate(offset),
            uv,
            crate::tokens::overlay::FILL_STRONG,
        );
    }
    // Mostly the chat colour on top, so text stays as readable as without a picture.
    let veil = crate::theme::palette(ui).chat_bg.gamma_multiply(0.82);
    painter.rect_filled(area, 0.0, veil);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{ConversationKind, UserId};

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    #[test]
    fn a_missing_picture_is_read_once_it_is_chosen_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.png");
        let path = file.to_str().unwrap();
        let ctx = Context::default();
        assert!(matches!(wait_picture(&ctx, path), Picture::Unreadable));
        image::RgbImage::new(3000, 30).save(&file).unwrap();
        assert!(matches!(wait_picture(&ctx, path), Picture::Unreadable));
        forget(&ctx, path);
        let Picture::Ready(texture) = wait_picture(&ctx, path) else {
            panic!("not read");
        };
        assert_eq!(texture.size()[0], MAX_SIDE as usize);
        // Not a regular file.
        let folder = dir.path().to_str().unwrap();
        assert!(matches!(wait_picture(&ctx, folder), Picture::Unreadable));
    }

    #[test]
    fn friends_and_groups_with_a_picture_get_one() {
        let mut c = Conversation::new(
            ConvId::new("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Lan",
        );
        assert_eq!(picture(&c), None, "no picture");
        c.avatar_url = Some("https://ex.test/a.jpg".into());
        assert_eq!(picture(&c), Some("https://ex.test/a.jpg"));
        c.stranger = true;
        assert_eq!(picture(&c), None, "a stranger");
    }

    #[test]
    fn the_logs_text_reads_on_every_drawn_background_with_every_accent() {
        use crate::look::Accent;
        let mut low = Vec::new();
        for dark in [false, true] {
            let theme = usize::from(dark);
            let base = crate::theme::palette_of(dark).chat_bg;
            let mut grounds = vec![base, base.blend(ink(dark))];
            grounds.extend(COLOURS.iter().map(|c| c[theme]));
            grounds.extend(
                GRADIENTS
                    .iter()
                    .flat_map(|g| [g[2 * theme], g[2 * theme + 1]]),
            );
            for accent in Accent::ALL {
                let p = crate::theme::palette_with(dark, accent);
                for ground in &grounds {
                    for (name, ink, under) in [
                        ("text", p.text, *ground),
                        ("text_secondary", p.text_secondary, *ground),
                        ("time", p.time_text, *ground),
                        ("accent", p.primary, ground.blend(p.notice_bg)),
                        ("pill", p.day_pill_text, ground.blend(p.day_pill)),
                        ("notice", p.text_secondary, ground.blend(p.notice_bg)),
                    ] {
                        let ratio = crate::theme::contrast(ink, under);
                        if ratio < 4.5 {
                            low.push(format!("{accent:?} {dark} {name} on {under:?}: {ratio:.2}"));
                        }
                    }
                }
            }
        }
        assert!(low.is_empty(), "{}", low.join("\n"));
    }
}
