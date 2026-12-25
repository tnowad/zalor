//! "Copy text" in the picture viewer: the recognised words over the picture, chosen with the
//! mouse or a finger like text, at any zoom and rotation.
//!
//! The picture is read as it is turned in the viewer, so a sideways photo is read after it is
//! rotated upright; the words' places are then fractions of the picture as shown.

use std::sync::{Arc, Mutex, PoisonError};

use egui::{Context, CornerRadius, CursorIcon, Id, Key, Pos2, Rect, Sense, Ui, vec2};
use image::imageops;
use zalor_model::State;
use zalor_ocr::Page;

use super::{Job, Pages, actions, engine, failure, marks_note};
use crate::components::button::Button;
use crate::i18n::t;
use crate::tokens::{pad, space, text};
use crate::{input_mode, theme};

/// How far beside a word a press still takes it: mouse, finger.
const SLOP: (f32, f32) = (3.0, 10.0);

enum Status {
    /// The picture's bytes are being fetched again.
    Waiting,
    Reading(Job),
    Done(Pages),
}

struct Reading {
    url: String,
    turns: u8,
    status: Status,
    /// The first and last chosen word by number (either may be the earlier).
    chosen: Option<(usize, usize)>,
    /// A drag that started on a word and is choosing.
    choosing: bool,
    copied: bool,
}

type Shared = Arc<Mutex<Reading>>;

fn id() -> Id {
    Id::unique("zalor-ocr-viewer")
}

fn get(ctx: &Context) -> Option<Shared> {
    ctx.data(|d| d.get_temp::<Shared>(id()))
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, Reading> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the viewer is in text mode.
pub(crate) fn is_on(ctx: &Context) -> bool {
    get(ctx).is_some()
}

/// Leaves text mode, stops the work and forgets what was read.
pub(crate) fn stop(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Shared>(id()));
}

fn start(ctx: &Context, url: &str, turns: u8) {
    let reading = Reading {
        url: url.to_owned(),
        turns,
        status: Status::Waiting,
        chosen: None,
        choosing: false,
        copied: false,
    };
    ctx.data_mut(|d| d.insert_temp(id(), Arc::new(Mutex::new(reading))));
    ctx.request_repaint();
}

/// The viewer's button: in or out of text mode for the picture shown.
pub(crate) fn toggle(ctx: &Context, url: &str, turns: u8) {
    if is_on(ctx) {
        stop(ctx);
    } else if engine(ctx).is_some() {
        start(ctx, url, turns);
    }
}

/// Call every frame before anything is drawn: keeps text mode with the picture shown (`blocked`
/// is block sharing, which stops it as it stops copying), and moves the work on.
pub(crate) fn sync(ctx: &Context, state: &State, url: &str, turns: u8, blocked: bool) {
    let Some(shared) = get(ctx) else {
        return;
    };
    let (other, turned) = {
        let r = lock(&shared);
        (r.url != url, r.turns != turns)
    };
    if blocked || other {
        stop(ctx);
        return;
    }
    if turned {
        start(ctx, url, turns);
        return;
    }
    let mut r = lock(&shared);
    match &r.status {
        Status::Waiting => {
            let bytes = crate::media::full_bytes(ctx, state, url);
            if let (Some(bytes), Some(engine)) = (bytes, engine(ctx)) {
                let load = move || {
                    let picture = crate::picture::decode(&bytes).ok()?.to_rgba8();
                    Some(vec![match turns {
                        1 => imageops::rotate90(&picture),
                        2 => imageops::rotate180(&picture),
                        3 => imageops::rotate270(&picture),
                        _ => picture,
                    }])
                };
                r.status = Status::Reading(Job::start(ctx, engine, load));
            } else if matches!(state.media(url), Some(zalor_model::Media::Failed)) {
                r.status = Status::Done(Err(zalor_ocr::Error::BadPicture));
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        Status::Reading(job) => {
            if let Some(done) = job.poll(ctx) {
                r.status = Status::Done(done);
            }
        }
        Status::Done(_) => {}
    }
}

fn page(status: &Status) -> Option<&Page> {
    match status {
        Status::Done(Ok(pages)) => pages.first(),
        _ => None,
    }
}

fn is_chosen(chosen: Option<(usize, usize)>, word: usize) -> bool {
    chosen.is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&word))
}

fn on_screen(picture: Rect, r: zalor_ocr::Rect) -> Rect {
    Rect::from_min_size(
        picture.min + vec2(r.x * picture.width(), r.y * picture.height()),
        vec2(r.w * picture.width(), r.h * picture.height()),
    )
}

/// The word under `at`, the nearest within `slop` of it (`f32::INFINITY` for the nearest of
/// all, to draw a choice on past the words).
fn word_at(page: &Page, picture: Rect, at: Pos2, slop: f32) -> Option<usize> {
    page.words()
        .map(|w| on_screen(picture, w.rect).distance_sq_to_pos(at))
        .enumerate()
        .filter(|(_, d)| *d <= slop * slop)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// The words over the picture at `picture` (the whole picture as drawn), within `area`. A drag
/// that starts on a word chooses; one that starts beside the words moves the picture by the
/// returned amount.
pub(crate) fn overlay(ui: &Ui, picture: Rect, area: Rect) -> egui::Vec2 {
    let Some(shared) = get(ui.ctx()) else {
        return egui::Vec2::ZERO;
    };
    let mut r = lock(&shared);
    let Reading {
        status,
        chosen,
        choosing,
        copied,
        ..
    } = &mut *r;
    let Some(page) = page(status) else {
        return egui::Vec2::ZERO;
    };
    let shown = picture.intersect(area);
    let response = ui.interact(shown, id().with("words"), Sense::click_and_drag());
    let slop = if input_mode::is_touch(ui.ctx()) {
        SLOP.1
    } else {
        SLOP.0
    };
    let (pinch, shift, press, hover) = ui.input(|i| {
        (
            i.multi_touch().is_some(),
            i.modifiers.shift,
            i.pointer.press_origin(),
            i.pointer.hover_pos(),
        )
    });
    let mut pan = egui::Vec2::ZERO;
    if response.drag_started() {
        let hit = press.and_then(|p| word_at(page, picture, p, slop));
        *choosing = hit.is_some() && !pinch;
        if let Some(word) = hit.filter(|_| *choosing) {
            *chosen = Some((word, word));
            *copied = false;
        }
    }
    if response.dragged() && !pinch {
        if *choosing {
            let at = response.interact_pointer_pos();
            let head = at.and_then(|p| word_at(page, picture, p, f32::INFINITY));
            if let (Some((anchor, _)), Some(head)) = (*chosen, head) {
                *chosen = Some((anchor, head));
            }
        } else {
            pan = response.drag_delta();
        }
    }
    if response.clicked() {
        let hit = response
            .interact_pointer_pos()
            .and_then(|p| word_at(page, picture, p, slop));
        *chosen = match (hit, *chosen) {
            (Some(word), Some((anchor, _))) if shift => Some((anchor, word)),
            (Some(word), _) => Some((word, word)),
            (None, _) => None,
        };
        *copied = false;
    }
    if hover.is_some_and(|p| word_at(page, picture, p, slop).is_some()) {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    let p = theme::palette(ui);
    let painter = ui.painter().with_clip_rect(area);
    for (i, word) in page.words().enumerate() {
        let rect = on_screen(picture, word.rect).expand(1.0);
        let fill = if is_chosen(*chosen, i) {
            p.primary.gamma_multiply(0.45)
        } else {
            p.primary.gamma_multiply(0.14)
        };
        painter.rect_filled(rect, CornerRadius::same(crate::tokens::radius::SMALL), fill);
    }
    pan
}

/// The keys of text mode; returns whether Escape was taken (it leaves text mode, not the
/// viewer).
pub(crate) fn keys(ctx: &Context) -> bool {
    let Some(shared) = get(ctx) else {
        return false;
    };
    let mut r = lock(&shared);
    let (escape, all, copy) = ctx.input(|i| {
        let command = i.modifiers.command;
        (
            i.key_pressed(Key::Escape),
            command && i.key_pressed(Key::A),
            command && i.key_pressed(Key::C) || i.events.contains(&egui::Event::Copy),
        )
    });
    if escape {
        drop(r);
        stop(ctx);
        return true;
    }
    if all && let Some(len) = page(&r.status).map(Page::len).filter(|n| *n > 0) {
        r.chosen = Some((0, len - 1));
    }
    if copy && let Some(text) = chosen_text(&r) {
        ctx.copy_text(text);
        r.copied = true;
    }
    false
}

fn chosen_text(r: &Reading) -> Option<String> {
    let page = page(&r.status)?;
    r.chosen?;
    Some(page.text_of(|i| is_chosen(r.chosen, i)))
}

/// The bar of text mode, its bottom edge at `bottom`: what is going on, the copy buttons, and
/// what can be done with what was read (of the choice, or of everything). Returns whether an
/// action leaves the viewer.
pub(crate) fn panel(ui: &mut Ui, screen: Rect, bottom: f32) -> bool {
    let ctx = ui.ctx().clone();
    let Some(shared) = get(&ctx) else {
        return false;
    };
    let mut r = lock(&shared);
    let info = engine(&ctx).map(|e| e.info());
    let width = (screen.width() - 2.0 * space::M).min(640.0);
    let mut close = false;
    let mut left = false;
    egui::Area::new(id().with("panel"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(Pos2::new(screen.center().x, bottom))
        .show(&ctx, |ui| {
            let p = theme::palette(ui);
            egui::Frame::new()
                .fill(p.surface)
                .corner_radius(crate::tokens::radius::CARD)
                .inner_margin(egui::Margin::symmetric(pad::L, pad::M))
                .show(ui, |ui| {
                    ui.set_width(width - 2.0 * f32::from(pad::L));
                    let note = |ui: &mut Ui, words: &str| {
                        ui.label(
                            egui::RichText::new(words)
                                .font(theme::regular(text::SMALL))
                                .color(p.text_secondary),
                        );
                    };
                    let found = page(&r.status).filter(|p| !p.is_empty());
                    let all = found.map(Page::text);
                    let chosen = chosen_text(&r);
                    match &r.status {
                        Status::Waiting | Status::Reading(_) => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                note(ui, t("ocr.reading"));
                            });
                        }
                        Status::Done(Err(e)) => note(ui, failure(e)),
                        Status::Done(Ok(_)) if all.is_none() => note(ui, t("ocr.none")),
                        Status::Done(Ok(_)) if r.copied => note(ui, t("ocr.copied")),
                        Status::Done(Ok(_)) => note(ui, t("ocr.hint")),
                    }
                    if let Some(words) = info.and_then(marks_note) {
                        note(ui, words);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if let Some(all) = &all {
                            if Button::primary(t("ocr.copy"))
                                .enabled(chosen.is_some())
                                .show(ui)
                                .clicked()
                                && let Some(chosen) = &chosen
                            {
                                ui.ctx().copy_text(chosen.clone());
                                r.copied = true;
                            }
                            if Button::secondary(t("ocr.copy_all")).show(ui).clicked() {
                                ui.ctx().copy_text(all.clone());
                                r.copied = true;
                            }
                        }
                        close = Button::text(t("ocr.done")).show(ui).clicked();
                    });
                    if let Some(of) = chosen.as_ref().or(all.as_ref()) {
                        let found = actions::actions(of);
                        // On a phone held sideways they must not cover the picture.
                        let most = (screen.height() * 0.25).max(44.0);
                        egui::ScrollArea::vertical()
                            .id_salt("ocr-actions")
                            .max_height(most)
                            .show(ui, |ui| left = actions::show(ui, &found));
                    }
                });
        });
    drop(r);
    if close || left {
        stop(&ctx);
    }
    left
}

/// Everything read in the picture shown, for tests.
#[cfg(test)]
pub(crate) fn read_text(ctx: &Context) -> Option<String> {
    let shared = get(ctx)?;
    let r = lock(&shared);
    match &r.status {
        Status::Done(Ok(pages)) => Some(super::text_of(pages)),
        _ => None,
    }
}
