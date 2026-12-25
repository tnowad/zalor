//! The group link (get, create, revoke, copy) and joining a group by link.

use crate::tokens::text;
use egui::{Context, RichText, Ui};
use zalor_model::group_admin::{Action, JoinOutcome, parse_group_link};
use zalor_model::{AdminCommand, ConvId, State};

use super::glyphs;
use super::{Out, error_line, pad};
use crate::components::button::Button;
use crate::components::loading;
use crate::components::text_field::TextField;
use crate::group_invite as invite;
use crate::i18n::{t, tf};
use crate::keyboard::Kind;
use crate::tokens::space;
use crate::{modal, theme};

pub struct LinkDialog {
    pub conv: ConvId,
    copied: bool,
    /// The QR code of the link it was drawn from, once asked for.
    qr: Option<(String, egui::TextureHandle, egui::ColorImage)>,
    show_qr: bool,
}

impl LinkDialog {
    pub fn new(conv: ConvId) -> Self {
        Self {
            conv,
            copied: false,
            qr: None,
            show_qr: false,
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, state: &State, error: Option<&str>) -> Out {
        let mut out = Out::default();
        let ((), closed) = modal::show(
            ctx,
            "group-admin-link",
            t("gadmin.link_title"),
            440.0,
            true,
            |ui| {
                self.body(ui, state, error, &mut out);
            },
        );
        out.close |= closed;
        out
    }

    fn body(&mut self, ui: &mut Ui, state: &State, error: Option<&str>, out: &mut Out) {
        let p = theme::palette(ui);
        let admin = state.may(&self.conv, Action::Manage);
        let info = state.group_admin().info(&self.conv);
        let link = info.and_then(|i| i.link.as_ref());
        let approval = info.is_some_and(|i| i.settings.join_appr);
        let conv = self.conv.clone();
        ui.add_space(space::L);
        error_line(ui, error);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(crate::tokens::pad::XL, 0))
            .show(ui, |ui| match (info.is_some_and(|i| i.loaded), link) {
                (false, None) => loading::show(ui, Some(t("common.loading"))),
                (_, Some(l)) if l.enabled && l.url.is_some() => {
                    ui.label(t(if approval {
                        "gadmin.link_on_approval"
                    } else {
                        "gadmin.link_on"
                    }));
                }
                _ => {
                    ui.label(RichText::new(t("gadmin.link_off")).color(p.text_secondary));
                }
            });
        ui.add_space(space::M);
        if let Some(url) = link.filter(|l| l.enabled).and_then(|l| l.url.as_deref()) {
            pad(ui, |ui| {
                let mut shown = url.to_owned();
                let label = format!("{} {}", glyphs::COPY, t("gadmin.copy_link"));
                let field = TextField::new("group-link-url", &mut shown)
                    .name(t("a11y.group_link"))
                    .kind(Kind::Code);
                let copy = field_and_button(ui, field, &label, true);
                if copy.1 {
                    ui.ctx().copy_text(url.to_owned());
                    self.copied = true;
                }
            });
            ui.add_space(space::S);
            pad(ui, |ui| {
                if Button::secondary(t("ginvite.share_title"))
                    .show(ui)
                    .clicked()
                {
                    invite::request(
                        ui.ctx(),
                        invite::Request::ShareLink {
                            conv: conv.clone(),
                            to: Vec::new(),
                        },
                    );
                    out.close = true;
                }
            });
            ui.add_space(space::S);
            self.qr_section(ui, url);
            if self.copied {
                pad(ui, |ui| {
                    ui.label(RichText::new(t("gadmin.copied")).color(p.primary));
                });
            }
            ui.add_space(space::M);
        }
        if admin {
            pad(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let enabled = link.is_some_and(|l| l.enabled);
                    if enabled {
                        if Button::secondary(t("gadmin.new_link")).show(ui).clicked() {
                            self.copied = false;
                            out.admin
                                .push(AdminCommand::EnableLink { conv: conv.clone() });
                        }
                        if Button::danger(t("gadmin.turn_off_link")).show(ui).clicked() {
                            out.admin
                                .push(AdminCommand::DisableLink { conv: conv.clone() });
                        }
                    } else if Button::secondary(t("gadmin.turn_on_link"))
                        .show(ui)
                        .clicked()
                    {
                        out.admin
                            .push(AdminCommand::EnableLink { conv: conv.clone() });
                    }
                });
            });
            if link.is_some_and(|l| l.enabled) {
                pad(ui, |ui| {
                    ui.label(RichText::new(t("gadmin.new_link_note")).color(p.text_secondary));
                });
            }
        } else {
            pad(ui, |ui| {
                ui.label(RichText::new(t("gadmin.link_admin_only")).color(p.text_secondary));
            });
        }
        ui.add_space(space::L);
    }
}

impl LinkDialog {
    /// The toggle for the QR code, and the code while it is shown.
    fn qr_section(&mut self, ui: &mut Ui, url: &str) {
        pad(ui, |ui| {
            let toggle = if self.show_qr {
                "gadmin.hide_qr"
            } else {
                "gadmin.show_qr"
            };
            if Button::secondary(t(toggle)).show(ui).clicked() {
                self.show_qr = !self.show_qr;
            }
        });
        if self.show_qr {
            self.qr_code(ui, url);
        }
    }

    /// The link as a QR code to scan, with a button that copies the picture.
    fn qr_code(&mut self, ui: &mut Ui, url: &str) {
        if self.qr.as_ref().is_none_or(|(of, ..)| of != url) {
            self.qr = qr_image(url).map(|image| {
                let texture = ui.ctx().load_texture(
                    "group-link-qr",
                    image.clone(),
                    egui::TextureOptions::NEAREST,
                );
                (url.to_owned(), texture, image)
            });
        }
        let Some((_, texture, image)) = &self.qr else {
            return;
        };
        ui.vertical_centered(|ui| {
            ui.add(
                egui::Image::new(texture)
                    .fit_to_exact_size(egui::Vec2::splat(ui.available_width().min(220.0))),
            );
            if Button::secondary(t("gadmin.copy_qr")).show(ui).clicked() {
                ui.ctx().copy_image(image.clone());
                self.copied = true;
            }
        });
    }
}

/// `url` as a QR picture, or `None` when it is too long for one.
fn qr_image(url: &str) -> Option<egui::ColorImage> {
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    let size = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    crate::qr::to_color_image(&zalor_model::QrImage::Modules { size, dark }).ok()
}

/// "Join a group by link".
pub struct JoinDialog {
    input: String,
    /// The link that was looked up or sent last.
    asked: Option<String>,
    sent: bool,
}

impl JoinDialog {
    pub fn new(link: Option<String>) -> Self {
        Self {
            input: link.unwrap_or_default(),
            asked: None,
            sent: false,
        }
    }

    /// The link in the field, when it is one.
    pub fn link(&self) -> Option<String> {
        parse_group_link(&self.input)
    }

    pub(super) fn show(&mut self, ctx: &Context, state: &State, error: Option<&str>) -> Out {
        let mut out = Out::default();
        let ((), closed) = modal::show(
            ctx,
            "group-admin-join",
            t("gadmin.join_title"),
            420.0,
            true,
            |ui| {
                self.body(ui, state, error, &mut out);
            },
        );
        out.close |= closed;
        out
    }

    fn body(&mut self, ui: &mut Ui, state: &State, error: Option<&str>, out: &mut Out) {
        let p = theme::palette(ui);
        let link = self.link();
        if error.is_some() {
            // A failed join can be tried again.
            self.sent = false;
        }
        ui.add_space(space::L);
        pad(ui, |ui| {
            let input = TextField::new("group-join-link", &mut self.input)
                .hint(t("gadmin.join_hint"))
                .kind(Kind::Code);
            let (field, pressed) =
                field_and_button(ui, input, t("gadmin.join_lookup"), link.is_some());
            let go = pressed
                || (field.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && link.is_some());
            if go && let Some(l) = &link {
                self.asked = Some(l.clone());
                self.sent = false;
                out.admin
                    .push(AdminCommand::PreviewLink { link: l.clone() });
            }
        });
        if !self.input.trim().is_empty() && link.is_none() {
            pad(ui, |ui| {
                ui.label(RichText::new(t("gadmin.err_link")).color(p.error));
            });
        }
        error_line(ui, error);
        let admin = state.group_admin();
        let preview = admin
            .join_preview()
            .filter(|pv| Some(&pv.link) == self.asked.as_ref());
        if let Some(pv) = preview {
            ui.add_space(space::M);
            pad(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&pv.name).font(theme::semibold(text::SUBTITLE)));
                    ui.label(
                        RichText::new(tf("gadmin.join_members", &[("n", &pv.members.to_string())]))
                            .color(p.text_secondary),
                    );
                    if !pv.description.is_empty() {
                        ui.label(&pv.description);
                    }
                });
            });
            ui.add_space(space::S);
            pad(ui, |ui| {
                if Button::primary(t("gadmin.join_confirm"))
                    .enabled(!self.sent)
                    .show(ui)
                    .clicked()
                {
                    self.sent = true;
                    out.admin.push(AdminCommand::JoinLink {
                        link: pv.link.clone(),
                    });
                }
            });
        }
        if self.sent
            && let Some((l, outcome)) = admin.join_outcome()
            && Some(l) == self.asked.as_ref()
        {
            ui.add_space(space::S);
            pad(ui, |ui| {
                let (text, color) = match outcome {
                    JoinOutcome::Joined => (t("gadmin.join_done"), p.primary),
                    JoinOutcome::Waiting => (t("gadmin.join_waiting"), p.text),
                    JoinOutcome::Blocked => (t("gadmin.join_blocked"), p.error),
                };
                ui.label(RichText::new(text).color(color));
            });
        }
        ui.add_space(space::L);
    }
}

/// A one-line field with its button: beside it, or under it on a narrow sheet. Returns the
/// field's response and whether the button was pressed.
fn field_and_button(
    ui: &mut Ui,
    field: TextField<'_>,
    label: &str,
    enabled: bool,
) -> (egui::Response, bool) {
    let button = |ui: &mut Ui| Button::secondary(label).enabled(enabled).show(ui).clicked();
    if ui.available_width() < 340.0 {
        let response = field.show(ui);
        (response, button(ui))
    } else {
        ui.horizontal(|ui| {
            let width = ui.available_width() - 130.0;
            let response = ui
                .allocate_ui(egui::vec2(width, 0.0), |ui| field.show(ui))
                .inner;
            (response, button(ui))
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_link_becomes_a_square_picture() {
        let image = qr_image("https://zalo.me/g/abcdef123").unwrap();
        assert_eq!(image.size[0], image.size[1]);
        assert!(image.pixels.contains(&egui::Color32::BLACK));
        assert_eq!(qr_image(&"x".repeat(5_000)), None);
    }
}
