//! The link card above the composer (Zalo PC `.chat-input-link-preview`: a 64 px thumbnail, the
//! title, the description and the site, with a close button; docs/re/link-preview.md).
//!
//! Looks (`compact-app-pc.*.css`): the card has a subtle surface fill, 4 px corners, 8 px padding
//! and 12 px between thumbnail and text. Title 14 px medium, description and site 14 px on a
//! 20 px line; the site is in the information colour. The thumbnail is 64 px, 4 px corners.
//! Clicking the card opens the link, the X closes it (`closeLinkPreview`).

use egui::{Rect, Sense, Ui, vec2};
use zalor_model::{ConvId, OutLink, State};

use crate::i18n::t;
use crate::message_parts::{paint_cover, placeholder};

/// Thumbnail edge.
const THUMB: f32 = 64.0;
/// Space to keep clear for the close button on the text's right.
const CLOSE_SPACE: f32 = 36.0;

/// Draws `conv`'s card, if any. Returns `true` when the user closed it.
pub(super) fn show(ui: &mut Ui, state: &State, conv: &ConvId) -> bool {
    let Some(link) = state.link_preview(conv) else {
        return false;
    };
    card(ui, state, link)
}

fn card(ui: &mut Ui, state: &State, link: &OutLink) -> bool {
    let p = crate::theme::palette(ui);
    let mut closed = false;
    let mut opened = false;
    let inner = crate::widgets::chip_inset().show(ui, |ui| {
        let frame = egui::Frame::new()
            .fill(p.page_bg)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(THUMB, THUMB), Sense::hover());
                    match (!link.thumb.is_empty())
                        .then(|| crate::media::texture(ui, state, &link.thumb))
                        .flatten()
                    {
                        Some(texture) => paint_cover(ui, &texture, rect, 4.0),
                        None => placeholder(ui, rect, crate::icons::IMAGE, 4),
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let width = (ui.available_width() - CLOSE_SPACE).max(60.0);
                        let row = |ui: &mut Ui, text: &str, font, color| {
                            let mut job = egui::text::LayoutJob::simple_singleline(
                                text.to_owned(),
                                font,
                                color,
                            );
                            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
                            ui.label(job);
                        };
                        let title = if link.title.is_empty() {
                            link.href.as_str()
                        } else {
                            link.title.as_str()
                        };
                        row(ui, title, crate::theme::semibold(14.0), p.text);
                        if !link.desc.is_empty() {
                            row(ui, &link.desc, crate::theme::regular(14.0), p.text);
                        }
                        row(ui, &link.src, crate::theme::regular(14.0), p.primary);
                    });
                });
            });
        let rect = frame.response.rect;
        let id = ui.scope_id().with("link-card");
        if ui
            .interact(rect, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            opened = true;
        }
        // Top right, 8 px in (`.preview-close`).
        let button = Rect::from_min_size(
            egui::pos2(rect.right() - 8.0 - 24.0, rect.top() + 8.0),
            vec2(24.0, 24.0),
        );
        let mut close_ui = ui.new_child(egui::UiBuilder::new().max_rect(button));
        closed = crate::widgets::icon_button(
            &mut close_ui,
            crate::icons::X,
            24.0,
            t("common.close"),
            true,
            false,
        )
        .clicked();
    });
    let _ = inner;
    if opened && !closed {
        ui.ctx().open_url(egui::OpenUrl::new_tab(&link.href));
    }
    closed
}
