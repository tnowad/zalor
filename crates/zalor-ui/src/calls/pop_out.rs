//! The call in its own small window that stays on top of other programs: the peer (and their
//! picture), mute, camera and hang up. Desktop only: the web and Android have one window
//! (Android uses picture in picture). Wayland compositors decide about "on top" themselves and
//! most ignore the request.

use egui::{CornerRadius, TextureHandle, ViewportBuilder, ViewportId, vec2};
use zalor_model::{Call, CallPhase, Timestamp};

use crate::calls::call_bar::{self, CallAction};
use crate::i18n::t;
use crate::tokens::{overlay, pad, radius, space, status, text};
use crate::{input_mode, theme};

/// Whether this platform can open a second window.
pub(crate) fn available(ctx: &egui::Context) -> bool {
    !ctx.embed_viewports()
}

pub(crate) fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("zalor-call-window")
}

/// What the user did in the small window.
pub(crate) enum PopOut {
    Stay,
    Do(CallAction),
    /// Back to the main window (its button, or the window was closed).
    Close,
}

/// Draws the window for this frame; it is gone in the first frame this is not called.
pub(crate) fn show(
    ctx: &egui::Context,
    call: &Call,
    now: Timestamp,
    picture: Option<&TextureHandle>,
) -> PopOut {
    let height = if call.video { 230.0 } else { 120.0 };
    let builder = ViewportBuilder::default()
        .with_title(t("call.window_title"))
        .with_inner_size([300.0, height])
        .with_min_inner_size([220.0, 110.0])
        .with_always_on_top();
    ctx.show_viewport_immediate(viewport_id(), builder, |ui, _| {
        let mut out = PopOut::Stay;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(overlay::STAGE).inner_margin(pad::M))
            .show(ui, |ui| out = body(ui, call, now, picture));
        if ui.input(|i| i.viewport().close_requested()) {
            out = PopOut::Close;
        }
        out
    })
}

fn body(ui: &mut egui::Ui, call: &Call, now: Timestamp, picture: Option<&TextureHandle>) -> PopOut {
    let mut out = PopOut::Stay;
    let height = input_mode::target(ui.ctx(), 28.0);
    let button = |label: &str, fill| call_bar::filled(label, fill).min_size(vec2(56.0, height));
    egui::Panel::bottom("zalor-call-window-buttons")
        .frame(egui::Frame::new())
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if call.phase != CallPhase::Ending {
                    let mute = if call.muted {
                        "call.unmute"
                    } else {
                        "call.mute"
                    };
                    if ui.add(button(t(mute), overlay::FILL_STRONG)).clicked() {
                        out = PopOut::Do(CallAction::Mute(!call.muted));
                    }
                    if call.video {
                        let camera = if call.camera_on {
                            "call.camera_off"
                        } else {
                            "call.camera_on"
                        };
                        if ui.add(button(t(camera), overlay::FILL_STRONG)).clicked() {
                            out = PopOut::Do(CallAction::Camera(!call.camera_on));
                        }
                    }
                    let leave = if call.group.is_some() {
                        "group_call.leave"
                    } else {
                        "call.hang_up"
                    };
                    if ui.add(button(t(leave), status::DECLINE)).clicked() {
                        out = PopOut::Do(CallAction::HangUp);
                    }
                }
                if ui.add(button(t("call.open_call"), overlay::FILL)).clicked() {
                    out = PopOut::Close;
                }
            });
        });
    if call.sharing {
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(t("call.lock_sharing_on"))
                    .font(theme::semibold(text::SMALL))
                    .color(status::DECLINE),
            );
        });
    }
    picture_only(ui, call, now, picture);
    out
}

/// Who and how long, and their picture: all of a small window but its buttons.
pub(crate) fn picture_only(
    ui: &mut egui::Ui,
    call: &Call,
    now: Timestamp,
    picture: Option<&TextureHandle>,
) {
    let name = call
        .group
        .as_ref()
        .map_or(call.peer_name.as_str(), |g| g.title.as_str());
    ui.vertical_centered(|ui| {
        let line = format!("{name} · {}", call_bar::status_text(call, now));
        ui.add(
            egui::Label::new(
                egui::RichText::new(line)
                    .font(theme::semibold(text::SMALL))
                    .color(overlay::FG),
            )
            .truncate(),
        );
        // Where there is a picture to have and none may show, a plain tile holds its place.
        if picture.is_none() && (call.video || call.group.is_some()) {
            let room = ui.available_size() - vec2(0.0, space::M);
            if room.x > 0.0 && room.y > 0.0 {
                let (tile, _) = ui.allocate_exact_size(room, egui::Sense::hover());
                ui.painter()
                    .rect_filled(tile, CornerRadius::same(radius::CARD), overlay::FILL);
            }
        }
        if let Some(tex) = picture {
            let size = tex.size_vec2();
            let room = ui.available_size() - vec2(0.0, space::M);
            let k = (room.x / size.x.max(1.0)).min(room.y / size.y.max(1.0));
            if k > 0.0 {
                ui.add(
                    egui::Image::from_texture((tex.id(), size * k))
                        .corner_radius(CornerRadius::same(radius::CARD)),
                );
            }
        }
    });
}
