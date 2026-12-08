//! The shared modal frame (docs/ui-reference.md §5 step 11): a centred card with an 8 px radius
//! and a soft shadow over a dark scrim, a 48 px header with the title and a close button.
//! Some modals (Settings) own their title and only borrow the close button, at the card's
//! top-right corner: see [`Header::Hidden`].

use crate::i18n::t;
use egui::{Align2, Context, CornerRadius, Frame, Id, Margin, Sense, Ui, vec2};

use crate::{icons, theme};

/// What the top of a modal looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Header {
    /// A 48 px title bar with a divider under it.
    Bar,
    /// The title bar without the divider (the body starts with its own cover or band).
    BarPlain,
    /// No title bar: the body draws its own title; the × floats at the card's top-right.
    Hidden,
}

/// Shows a modal titled `title`, `width` points wide. `closable` adds the × button and lets
/// Escape and the scrim close it. Returns what `body` returned and whether the modal was closed
/// (the close button, Escape or a click on the scrim).
pub fn show<T>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    body: impl FnOnce(&mut Ui) -> T,
) -> (T, bool) {
    show_with(ctx, id, title, width, closable, Header::Bar, body)
}

/// [`show`] with a choice of [`Header`].
pub fn show_with<T>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    header_kind: Header,
    body: impl FnOnce(&mut Ui) -> T,
) -> (T, bool) {
    let style = ctx.style_of(ctx.theme());
    let p = theme::palette_of(style.visuals.dark_mode);
    let frame = Frame::new()
        .fill(p.surface)
        .corner_radius(CornerRadius::same(8))
        .shadow(style.visuals.window_shadow)
        .inner_margin(Margin::ZERO);
    let mut close_button = false;
    // Small windows: the card shrinks to the window and its body scrolls.
    let screen = ctx.content_rect();
    let width = fit_width(width, screen.width());
    let header_height = if header_kind == Header::Hidden {
        0.0
    } else {
        HEADER
    };
    let max_body = (screen.height() - 2.0 * MARGIN - header_height).max(120.0);
    let response = egui::Modal::new(Id::unique(id))
        .backdrop_color(p.scrim)
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            // The area offers only what its last size was, so a tall body never got the room it
            // asked for and scrolled inside a short card. Say how much there is.
            ui.set_max_height(max_body + header_height);
            ui.spacing_mut().item_spacing.y = 0.0;
            let top = ui.cursor().min;
            if header_kind != Header::Hidden {
                let (header, _) = ui.allocate_exact_size(vec2(width, HEADER), Sense::hover());
                ui.painter().text(
                    header.left_center() + vec2(16.0, 0.0),
                    Align2::LEFT_CENTER,
                    title,
                    theme::semibold(16.0),
                    p.text,
                );
                if closable {
                    close_button = close(ui, header.right_center() - vec2(CLOSE_INSET, 0.0));
                }
                if header_kind == Header::Bar {
                    ui.painter()
                        .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));
                }
            }
            ui.spacing_mut().item_spacing.y = 6.0;
            let result = egui::ScrollArea::vertical()
                .id_salt((id, "body"))
                .max_height(max_body)
                .auto_shrink([false, true])
                .show(ui, body)
                .inner;
            if header_kind == Header::Hidden && closable {
                // Drawn after the body so it is on top of whatever the body put there.
                close_button = close(ui, top + vec2(width - CLOSE_INSET, CLOSE_INSET));
            }
            result
        });
    let closed = close_button || (closable && response.should_close());
    (response.inner, closed)
}

/// Distance of the × button's centre from the card's top and right edges.
const CLOSE_INSET: f32 = 24.0;

/// The × button, centred on `centre`: a 32 px target with a thin 18 px cross. Returns whether
/// it was clicked.
fn close(ui: &mut Ui, centre: egui::Pos2) -> bool {
    let p = theme::palette(ui);
    let rect = egui::Rect::from_center_size(centre, vec2(32.0, 32.0));
    let response = ui
        .interact(rect, ui.scope_id().with("modal-close"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("common.close"));
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.row_hover);
    }
    ui.painter().text(
        centre,
        Align2::CENTER_CENTER,
        icons::X,
        egui::FontId::proportional(18.0),
        p.text,
    );
    response.clicked()
}

/// Space kept between a modal and the window's edges.
const MARGIN: f32 = 12.0;
const HEADER: f32 = 48.0;

/// The width of a modal that wants `width` in a window `screen` wide.
pub fn fit_width(width: f32, screen: f32) -> f32 {
    width.min(screen - 2.0 * MARGIN).max(240.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::float_cmp, reason = "exact constants and clamped values")]
    fn modals_fit_small_windows() {
        assert_eq!(fit_width(400.0, 1280.0), 400.0);
        assert_eq!(fit_width(720.0, 480.0), 480.0 - 2.0 * MARGIN);
        assert_eq!(fit_width(720.0, 100.0), 240.0);
    }
}
