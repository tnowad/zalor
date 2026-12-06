//! The shared modal frame (docs/ui-reference.md §5 step 11): a centred card with an 8 px radius
//! and a soft shadow over a dark scrim, a 48 px header with the title and a close button.

use crate::i18n::t;
use egui::{Align, Align2, Context, CornerRadius, Frame, Id, Layout, Margin, Sense, Ui, vec2};

use crate::{icons, theme, widgets};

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
    let max_body = (screen.height() - 2.0 * MARGIN - HEADER).max(120.0);
    let response = egui::Modal::new(Id::unique(id))
        .backdrop_color(p.scrim)
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            // The area offers only what its last size was, so a tall body never got the room it
            // asked for and scrolled inside a short card. Say how much there is.
            ui.set_max_height(max_body + HEADER);
            ui.spacing_mut().item_spacing.y = 0.0;
            let (header, _) = ui.allocate_exact_size(vec2(width, 48.0), Sense::hover());
            ui.painter().text(
                header.left_center() + vec2(16.0, 0.0),
                Align2::LEFT_CENTER,
                title,
                theme::semibold(16.0),
                p.text,
            );
            if closable {
                let button = header.shrink2(vec2(10.0, 8.0));
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(button)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                close_button = widgets::icon_button(
                    &mut child,
                    icons::X,
                    32.0,
                    t("common.close"),
                    true,
                    false,
                )
                .clicked();
            }
            ui.painter()
                .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));
            ui.spacing_mut().item_spacing.y = 6.0;
            egui::ScrollArea::vertical()
                .id_salt((id, "body"))
                .max_height(max_body)
                .auto_shrink([false, true])
                .show(ui, body)
                .inner
        });
    let closed = close_button || (closable && response.should_close());
    (response.inner, closed)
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
