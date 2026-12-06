//! QR login screen (docs/ui-reference.md §2 S1, §5 step 13): the zalor icon and wordmark above
//! a card with the QR code in a frame and the login state under it.

use crate::i18n::{t, tf};
use std::time::Duration;

use egui::{
    Align, Color32, CornerRadius, Layout, RichText, TextureHandle, TextureOptions, Ui, vec2,
};
use zalor_model::{QrLogin, QrPhase, Session, State, Timestamp};

use crate::{brand, qr, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginAction {
    /// Request a (new) QR code.
    StartQr,
}

const QR_SIDE: f32 = 236.0;
const CARD_WIDTH: f32 = 480.0;

/// A filled button in the accent colour.
pub(crate) fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(text.to_owned())
            .color(Color32::WHITE)
            .font(theme::semibold(14.0)),
    )
    .fill(theme::LIGHT.primary)
    .corner_radius(6)
    .min_size(vec2(160.0, 36.0))
}

#[derive(Default)]
pub struct LoginScreen {
    /// The texture of QR generation `.0`, or the error decoding it.
    texture: Option<(u64, Result<TextureHandle, String>)>,
}

impl LoginScreen {
    pub fn show(&mut self, ui: &mut Ui, state: &State, now: Timestamp) -> Option<LoginAction> {
        let mut action = None;
        let p = theme::palette(ui);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    ui.add_space((ui.available_height() / 2.0 - 330.0).max(24.0));
                    ui.horizontal(|ui| {
                        let width = 64.0 + 12.0 + 96.0;
                        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                        if let Some(icon) = brand::icon(ui.ctx()) {
                            ui.add(egui::Image::new(&icon).fit_to_exact_size(vec2(56.0, 56.0)));
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("zalor")
                                .font(theme::semibold(32.0))
                                .color(p.text),
                        );
                    });
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(t("login.title"))
                            .size(15.0)
                            .color(p.text_secondary),
                    );
                    ui.add_space(20.0);
                    let card = egui::Frame::new()
                        .fill(p.surface)
                        .corner_radius(CornerRadius::same(12))
                        .shadow(ui.visuals().window_shadow)
                        .inner_margin(egui::Margin::ZERO);
                    card.show(ui, |ui| {
                        ui.set_width(CARD_WIDTH);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let (header, _) =
                            ui.allocate_exact_size(vec2(CARD_WIDTH, 48.0), egui::Sense::hover());
                        ui.painter().text(
                            header.center(),
                            egui::Align2::CENTER_CENTER,
                            t("login.qr_button"),
                            theme::semibold(16.0),
                            p.text,
                        );
                        ui.painter()
                            .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.add_space(24.0);
                        match state.session() {
                            Session::SignedOut => {
                                ui.label(t("login.scan_hint"));
                                ui.add_space(12.0);
                                if ui.add(primary_button(t("login.show_qr"))).clicked() {
                                    action = Some(LoginAction::StartQr);
                                }
                            }
                            Session::QrLogin(login) => action = self.qr(ui, login, now),
                            Session::SignedIn(account) => {
                                ui.label(tf(
                                    "login.signed_in_as",
                                    &[("name", &account.display_name)],
                                ));
                            }
                        }
                        ui.add_space(24.0);
                    });
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new(t("login.unofficial"))
                            .size(12.0)
                            .color(p.text_secondary),
                    );
                });
            });
        action
    }

    fn qr(&mut self, ui: &mut Ui, login: &QrLogin, now: Timestamp) -> Option<LoginAction> {
        let mut action = None;
        let dim = matches!(
            login.phase,
            QrPhase::Scanned { .. } | QrPhase::Expired | QrPhase::Failed { .. }
        );
        let p = theme::palette(ui);
        // The QR code sits in a white, bordered, rounded frame (white in both themes, so it scans).
        let (frame, _) =
            ui.allocate_exact_size(vec2(QR_SIDE + 24.0, QR_SIDE + 24.0), egui::Sense::hover());
        ui.painter().rect(
            frame,
            CornerRadius::same(8),
            Color32::WHITE,
            (1.0, p.divider),
            egui::StrokeKind::Inside,
        );
        let mut inner = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(frame.shrink(12.0))
                .layout(Layout::top_down(Align::Center)),
        );
        match (&login.image, self.texture_for(&inner, login)) {
            (Some(_), Some(Ok(texture))) => {
                let tint = if dim {
                    Color32::from_white_alpha(60)
                } else {
                    Color32::WHITE
                };
                inner.add(
                    egui::Image::new(&texture)
                        .fit_to_exact_size(vec2(QR_SIDE, QR_SIDE))
                        .tint(tint),
                );
            }
            (Some(_), Some(Err(e))) => {
                inner.colored_label(p.error, e);
            }
            _ => {
                inner.centered_and_justified(|ui| {
                    ui.add(egui::Spinner::new().color(theme::LIGHT.primary));
                });
            }
        }
        ui.add_space(12.0);
        match &login.phase {
            QrPhase::Requesting => {
                ui.label(t("login.requesting"));
            }
            QrPhase::Waiting { expires_at } => {
                ui.label(t("login.open_zalo"));
                if let Some(expires_at) = expires_at {
                    let left = (expires_at.millis() - now.millis()).max(0) / 1000;
                    ui.label(
                        RichText::new(tf("login.expires", &[("n", &left.to_string())])).weak(),
                    );
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
            }
            QrPhase::Scanned { display_name, .. } => {
                ui.label(RichText::new(tf("login.scanned_by", &[("name", display_name)])).strong());
                ui.label(t("login.confirm_phone"));
            }
            QrPhase::Expired => {
                ui.label(t("login.expired"));
                if ui.add(primary_button(t("login.new_code"))).clicked() {
                    action = Some(LoginAction::StartQr);
                }
            }
            QrPhase::Failed { reason } => {
                ui.colored_label(ui.visuals().error_fg_color, reason);
                if ui.add(primary_button(t("login.try_again"))).clicked() {
                    action = Some(LoginAction::StartQr);
                }
            }
        }
        action
    }

    /// The texture for the current QR image, uploaded once per generation.
    fn texture_for(&mut self, ui: &Ui, login: &QrLogin) -> Option<Result<TextureHandle, String>> {
        let image = login.image.as_ref()?;
        if self
            .texture
            .as_ref()
            .is_none_or(|(g, _)| *g != login.generation)
        {
            let texture = qr::to_color_image(image).and_then(|pixels| {
                crate::texture::load(ui.ctx(), "zalor-login-qr", pixels, TextureOptions::NEAREST)
                    .ok_or_else(|| "the QR code has no pixels".to_owned())
            });
            self.texture = Some((login.generation, texture));
        }
        self.texture.as_ref().map(|(_, t)| t.clone())
    }
}
