//! The pickers of how chats look: accent swatches, and the "Chat background" dialog for all
//! chats or one. Choices apply as they are made, so the log behind the dialog previews them.

use std::sync::Arc;
use std::sync::{Mutex, mpsc::Receiver};

use egui::accesskit::Role;
use egui::{
    Context, CornerRadius, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
};
use zalor_model::ConvId;

use crate::app_prefs::AppPrefs;
use crate::chat_bg;
use crate::components::{dialog, focus_ring};
use crate::i18n::{t, tf};
use crate::look::{Accent, Backdrop};
use crate::theme;
use crate::tokens::{space, text};
use crate::{input_mode, modal};

/// The side of a background's swatch.
const TILE: f32 = 64.0;
/// Of an accent's.
const DOT: f32 = 28.0;

#[derive(Clone, PartialEq, Eq)]
struct Open {
    /// The chat to set; `None` for all chats.
    conv: Option<ConvId>,
    /// Who asked: another account never gets a dialog left open.
    account: Option<String>,
}

fn open_id() -> Id {
    Id::unique("zalor-backdrop-dialog")
}

fn want_id() -> Id {
    Id::unique("zalor-backdrop-request")
}

/// The file dialog's answer on its way.
type Pick = Arc<Mutex<Receiver<Vec<std::path::PathBuf>>>>;

fn pick_id() -> Id {
    Id::unique("zalor-backdrop-pick")
}

/// Asks for the dialog: for `conv`, or for all chats.
pub(crate) fn request(ctx: &Context, conv: Option<ConvId>) {
    ctx.data_mut(|d| d.insert_temp(want_id(), conv));
    ctx.request_repaint();
}

/// A swatch that is one of a set: a ring when chosen, its name on hover and to screen readers.
fn swatch(
    ui: &mut Ui,
    side: f32,
    corner: u8,
    name: &str,
    selected: bool,
    paint: impl FnOnce(&egui::Painter, Rect),
) -> Response {
    let p = theme::palette(ui);
    let target = input_mode::target(ui.ctx(), side + 8.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(target), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, name));
    let tile = Rect::from_center_size(rect.center(), Vec2::splat(side));
    paint(
        &ui.painter().with_clip_rect(tile.intersect(ui.clip_rect())),
        tile,
    );
    let (grow, stroke) = if selected {
        (2.0, Stroke::new(2.0, p.primary))
    } else {
        (0.0, Stroke::new(1.0, p.divider))
    };
    ui.painter().rect_stroke(
        tile.expand(grow),
        CornerRadius::same(corner.saturating_add(2)),
        stroke,
        StrokeKind::Outside,
    );
    focus_ring(ui, &response, rect, corner, p.text);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(name)
}

/// The row of accent colours.
pub(crate) fn accent_row(ui: &mut Ui, current: &mut Accent) {
    let dark = ui.visuals().dark_mode;
    ui.label(t("look.accent"));
    ui.horizontal_wrapped(|ui| {
        for accent in Accent::ALL {
            let fill = theme::palette_with(dark, accent).primary_fill;
            let chosen = *current == accent;
            let clicked = swatch(ui, DOT, 14, t(accent.label_key()), chosen, |painter, r| {
                painter.circle_filled(r.center(), r.width() / 2.0, fill);
            })
            .clicked();
            if clicked {
                *current = accent;
            }
        }
    });
}

/// The drawn backgrounds, under their names.
fn choices() -> Vec<(Backdrop, String)> {
    let numbered = |key: &'static str, i: u8| tf(key, &[("n", &(i + 1).to_string())]);
    let count = |n: usize| 0..u8::try_from(n).unwrap_or(u8::MAX);
    std::iter::once((Backdrop::Default, t("look.default").to_owned()))
        .chain(
            count(chat_bg::COLOURS.len())
                .map(|i| (Backdrop::Colour(i), numbered("look.colour_n", i))),
        )
        .chain(
            count(chat_bg::GRADIENTS.len())
                .map(|i| (Backdrop::Gradient(i), numbered("look.gradient_n", i))),
        )
        .chain(
            count(chat_bg::PATTERNS.len())
                .map(|i| (Backdrop::Pattern(i), numbered("look.pattern_n", i))),
        )
        .collect()
}

/// The dialog, while asked for.
pub(crate) fn show(ctx: &Context, prefs: &mut AppPrefs) {
    if let Some(conv) = ctx.data_mut(|d| d.remove_temp::<Option<ConvId>>(want_id())) {
        let open = Open {
            conv,
            account: prefs.account.clone(),
        };
        ctx.data_mut(|d| {
            // A file still being chosen was for the chat asked about before.
            d.remove::<Pick>(pick_id());
            d.insert_temp(open_id(), open);
        });
    }
    let Some(open) = ctx.data(|d| d.get_temp::<Open>(open_id())) else {
        return;
    };
    let close = |ctx: &Context| {
        ctx.data_mut(|d| {
            d.remove::<Open>(open_id());
            d.remove::<Pick>(pick_id());
        });
    };
    if open.account != prefs.account {
        close(ctx);
        return;
    }
    // A chat without a choice of its own shows as "same as all chats".
    let own = match &open.conv {
        Some(conv) => prefs.chat_backdrops.get(conv.as_str()).cloned(),
        None => Some(prefs.look.backdrop.clone()),
    };
    let mut chosen = own.clone();
    let title = if open.conv.is_some() {
        t("look.background_chat")
    } else {
        t("look.background_all")
    };
    let mut done = false;
    let ((), closed) = modal::show_pinned(
        ctx,
        "zalor-backdrop",
        title,
        420.0,
        true,
        |ui, _| {
            dialog::body(ui, |ui| body(ui, open.conv.is_some(), &mut chosen));
        },
        |ui| {
            if dialog::Footer::new(t("look.done"))
                .without_cancel()
                .show(ui)
                .is_some()
            {
                done = true;
            }
        },
    );
    if chosen != own {
        match (&open.conv, chosen) {
            (Some(conv), Some(backdrop)) => {
                Arc::make_mut(&mut prefs.chat_backdrops).insert(conv.as_str().to_owned(), backdrop);
            }
            (Some(conv), None) => {
                Arc::make_mut(&mut prefs.chat_backdrops).remove(conv.as_str());
            }
            (None, Some(backdrop)) => prefs.look.backdrop = backdrop,
            (None, None) => {}
        }
    }
    if closed || done {
        close(ctx);
    }
}

fn body(ui: &mut Ui, one_chat: bool, chosen: &mut Option<Backdrop>) {
    if one_chat
        && crate::components::radio::Radio::new(
            ui.scope_id().with("same"),
            chosen.is_none(),
            t("look.same_as_all"),
        )
        .show_row(ui, None)
        .clicked()
    {
        *chosen = None;
    }
    let dark = ui.visuals().dark_mode;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(space::S);
        for (backdrop, name) in choices() {
            let selected = chosen.as_ref() == Some(&backdrop);
            if swatch(ui, TILE, 0, &name, selected, |painter, r| {
                chat_bg::fill(painter, r, 0, &backdrop, dark);
            })
            .clicked()
            {
                *chosen = Some(backdrop);
            }
        }
    });
    picture_controls(ui, chosen);
    ui.add_space(space::S);
    let p = theme::palette(ui);
    ui.label(
        egui::RichText::new(t("look.only_here"))
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

/// "Choose a picture", the chosen one and how much it is dimmed.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn picture_controls(ui: &mut Ui, chosen: &mut Option<Backdrop>) {
    let pick = pick_id();
    if let Some(rx) = ui.data(|d| d.get_temp::<Pick>(pick)) {
        use std::sync::mpsc::TryRecvError;
        let answer = rx.lock().map(|rx| rx.try_recv());
        if !matches!(answer, Ok(Err(TryRecvError::Empty))) {
            ui.data_mut(|d| d.remove::<Pick>(pick));
        }
        if let Ok(Ok(paths)) = answer
            && let Some(path) = paths.first().and_then(|p| p.to_str())
        {
            chat_bg::forget(ui.ctx(), path);
            *chosen = Some(Backdrop::Picture {
                path: path.to_owned(),
                dim: crate::look::DEFAULT_DIM,
            });
        }
    }
    ui.add_space(space::S);
    if crate::components::button::Button::secondary(t("look.choose_picture"))
        .show(ui)
        .clicked()
    {
        let rx = crate::attach::pick::spawn_dialog(crate::attach::pick::PickKind::Photos);
        ui.data_mut(|d| d.insert_temp::<Pick>(pick, Arc::new(Mutex::new(rx))));
    }
    let Some(Backdrop::Picture { path, dim }) = chosen else {
        return;
    };
    let picture = chat_bg::own_picture(ui.ctx(), path);
    let p = theme::palette(ui);
    let preview = egui::vec2(ui.available_width().min(TILE * 2.5), TILE * 1.5);
    match picture {
        chat_bg::Picture::Ready(texture) => {
            let (rect, _) = ui.allocate_exact_size(preview, Sense::hover());
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            chat_bg::cover(&painter, rect, &texture);
            let veil = p.chat_bg.gamma_multiply(f32::from(*dim) / 100.0);
            painter.rect_filled(rect, 0.0, veil);
        }
        chat_bg::Picture::Loading => {
            let (rect, _) = ui.allocate_exact_size(preview, Sense::hover());
            ui.put(rect, egui::Spinner::new());
        }
        chat_bg::Picture::Unreadable => {
            crate::components::note::error(ui, t("look.picture_unreadable"));
        }
    }
    let label = ui.label(t("look.dim"));
    ui.spacing_mut().interact_size.y = input_mode::target(ui.ctx(), ui.spacing().interact_size.y);
    crate::components::touch_rows(ui);
    ui.add(egui::Slider::new(dim, 0..=crate::look::MAX_DIM).suffix("%"))
        .labelled_by(label.id);
}

/// No file that stays on a phone or the web: a picture cannot be chosen there.
#[cfg(any(target_arch = "wasm32", target_os = "android"))]
fn picture_controls(_ui: &mut Ui, _chosen: &mut Option<Backdrop>) {}

#[cfg(all(test, not(any(target_arch = "wasm32", target_os = "android"))))]
mod tests {
    use super::*;

    #[test]
    fn a_picture_chosen_late_does_not_go_to_the_next_chat() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut prefs = AppPrefs::default();
        let frame = |prefs: &mut AppPrefs| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(ui.ctx(), prefs));
            out.textures_delta.clear();
        };
        request(&ctx, None);
        frame(&mut prefs);
        let (tx, rx) = std::sync::mpsc::channel();
        ctx.data_mut(|d| d.insert_temp::<Pick>(pick_id(), Arc::new(Mutex::new(rx))));
        request(&ctx, Some(ConvId::new("u:2")));
        frame(&mut prefs);
        let _ = tx.send(vec![std::path::PathBuf::from("/nowhere/a.png")]);
        frame(&mut prefs);
        assert!(prefs.chat_backdrops.is_empty());
        assert_eq!(prefs.look.backdrop, Backdrop::Default);
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_backdrop_picker_fits() {
        let mut prefs = AppPrefs::default();
        fits_a_finger("zalor-backdrop", |ui| {
            ui.ctx().data_mut(|d| {
                d.insert_temp(want_id(), Some(zalor_model::ConvId::new("u:2")));
            });
            show(ui.ctx(), &mut prefs);
        });
    }
}
