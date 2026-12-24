//! The link card above the composer (Zalo PC `.chat-input-link-preview`: a 64 px thumbnail, the
//! title, the description and the site, with a close button; docs/re/link-preview.md).
//!
//! Looks (`compact-app-pc.*.css`): the card has a subtle surface fill, 4 px corners, 8 px padding
//! and 12 px between thumbnail and text. Title 14 px medium, description and site 14 px on a
//! 20 px line; the site is in the information colour. The thumbnail is 64 px, 4 px corners.
//! Clicking the card opens the link, the X closes it (`closeLinkPreview`).

use crate::tokens::{pad, radius, text};
use egui::{Rect, Sense, Ui, vec2};
use zalor_model::{ConvId, OutLink, State};

use crate::components::icon_button::IconButton;
use crate::i18n::t;
use crate::input_mode;
use crate::message_parts::{paint_cover, placeholder};
use crate::tokens::space;

/// Thumbnail edge.
const THUMB: f32 = 64.0;
/// The side of the close button with a mouse.
const CLOSE: f32 = 24.0;

/// Draws `conv`'s card, if any. Returns `true` when the user closed it.
pub(super) fn show(ui: &mut Ui, state: &State, conv: &ConvId) -> bool {
    let Some(link) = state.link_preview(conv) else {
        return false;
    };
    crate::widgets::chip_inset().show(ui, |ui| {
        crate::e2ee::copy_line(ui, state, conv, "e2ee.copy_link");
    });
    card(ui, state, link)
}

fn card(ui: &mut Ui, state: &State, link: &OutLink) -> bool {
    let p = crate::theme::palette(ui);
    let mut closed = false;
    let mut opened = false;
    crate::widgets::chip_inset().show(ui, |ui| {
        let frame = egui::Frame::new()
            .fill(p.page_bg)
            .corner_radius(radius::SMALL)
            .inner_margin(egui::Margin::same(pad::M))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::L;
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
                        let close = input_mode::target(ui.ctx(), CLOSE);
                        let width = (ui.available_width() - close - space::L).max(60.0);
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
                        row(ui, title, crate::theme::semibold(text::BODY), p.text);
                        if !link.desc.is_empty() {
                            row(ui, &link.desc, crate::theme::regular(text::BODY), p.text);
                        }
                        row(ui, &link.src, crate::theme::regular(text::BODY), p.primary);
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
        let side = input_mode::target(ui.ctx(), CLOSE);
        let button = Rect::from_min_size(
            egui::pos2(rect.right() - space::M - side, rect.top() + space::M),
            vec2(side, side),
        );
        let mut close_ui = ui.new_child(egui::UiBuilder::new().max_rect(button));
        closed = IconButton::new(crate::icons::X, t("common.close"))
            .size(CLOSE)
            .show(&mut close_ui)
            .clicked();
    });
    if opened && !closed {
        ui.ctx().open_url(egui::OpenUrl::new_tab(&link.href));
    }
    closed
}
