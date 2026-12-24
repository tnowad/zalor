//! QR login screen (docs/ui-reference.md §2 S1, §5 step 13): the zalor icon and wordmark above
//! a card with the QR code in a frame and the login state under it.

use crate::i18n::{Lang, t, tf};
use std::time::Duration;

use egui::{
    Align, Color32, CornerRadius, Layout, RichText, TextureHandle, TextureOptions, Ui, vec2,
};
use zalor_model::{QrLogin, QrPhase, Session, State, Timestamp};

use crate::{brand, qr, theme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginAction {
    /// Request a (new) QR code.
    StartQr,
    /// "Sign in with phone number" and what its form asks.
    OpenPassword,
    Password(crate::password_ui::PasswordAction),
    /// A language link was clicked; the app stores the choice like the Settings switch does.
    SetLanguage(Lang),
}

/// The QR frame: 236 wide and at least 296 tall, 11 px of padding and a 1 px border; the QR
/// image fills its inside and the state's captions sit under it, inside the frame.
const QR_FRAME_WIDTH: f32 = 236.0;
const QR_FRAME_HEIGHT: f32 = 296.0;
const QR_PADDING: f32 = 11.0;
const QR_SIDE: f32 = QR_FRAME_WIDTH - 2.0 * QR_PADDING - 2.0;
/// The card is 540 wide with a 56 px header; the stack above it starts 68 px from the top.
const CARD_WIDTH: f32 = 540.0;
const CARD_HEADER: f32 = 56.0;
const TOP_SPACE: f32 = 68.0;

/// The "Tiếng Việt / English" links under the card: they switch the interface language at once
/// (the app also stores the choice, as the Settings page does).
fn language_links(ui: &mut Ui) -> Option<LoginAction> {
    let mut action = None;
    let p = theme::palette(ui);
    let current = crate::i18n::language();
    let gap = 10.0;
    let galleys: Vec<_> = Lang::ALL
        .into_iter()
        .rev()
        .map(|lang| {
            let font = if lang == current {
                theme::semibold(12.0)
            } else {
                theme::regular(12.0)
            };
            (
                lang,
                ui.painter()
                    .layout_no_wrap(lang.native_name().to_owned(), font, p.primary),
            )
        })
        .collect();
    let total = galleys.iter().map(|(_, g)| g.size().x + gap).sum::<f32>() - gap;
    let height = galleys.iter().map(|(_, g)| g.size().y).fold(0.0, f32::max);
    let (row, _) = ui.allocate_exact_size(vec2(total, height), egui::Sense::hover());
    let mut x = row.min.x;
    for (lang, galley) in galleys {
        let rect = egui::Rect::from_min_size(egui::pos2(x, row.min.y), galley.size());
        x = rect.max.x + gap;
        let response = ui
            .interact(
                rect,
                ui.scope_id().with(("login-lang", lang.code())),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().galley(rect.min, galley, Color32::PLACEHOLDER);
        if response.clicked() {
            action = Some(LoginAction::SetLanguage(lang));
        }
    }
    action
}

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

/// Puts a PNG of the login code where another app can pick it up (the phone's gallery).
pub type QrSaver = Box<dyn Fn(&[u8]) -> Result<(), String> + Send + Sync>;

static QR_SAVER: std::sync::OnceLock<QrSaver> = std::sync::OnceLock::new();

/// Offers "Save QR picture" under the login code. For a device that cannot scan its own screen
/// (Android); without a saver the button is not shown. Later calls are ignored.
pub fn set_qr_saver(saver: QrSaver) {
    let _ = QR_SAVER.set(saver);
}

/// The button that saves the code's picture, and how the last press went.
fn save_qr_row(ui: &mut Ui, saver: &QrSaver, login: &QrLogin, last: &mut Option<(u64, bool)>) {
    let Some(image) = login.image.as_ref() else {
        return;
    };
    ui.add_space(4.0);
    if ui.add(primary_button(t("login.save_qr"))).clicked() {
        let result = qr::to_png(image).and_then(|png| saver(&png));
        if let Err(e) = &result {
            log::warn!("cannot save the QR picture: {e}");
        }
        *last = Some((login.generation, result.is_ok()));
    }
    match *last {
        Some((generation, true)) if generation == login.generation => {
            ui.label(t("login.qr_saved"));
        }
        Some((generation, false)) if generation == login.generation => {
            ui.colored_label(ui.visuals().error_fg_color, t("login.qr_save_failed"));
        }
        _ => {}
    }
}

#[derive(Default)]
pub struct LoginScreen {
    /// The QR generation last saved as a picture, and whether that worked.
    qr_saved: Option<(u64, bool)>,
    /// The texture of QR generation `.0`, or the error decoding it.
    texture: Option<(u64, Result<TextureHandle, String>)>,
    password: crate::password_ui::PasswordInput,
    /// How tall the stack was on the last pass, to centre it in a window that is only a little
    /// taller than it.
    content_height: f32,
}

impl LoginScreen {
    pub fn show(&mut self, ui: &mut Ui, state: &State, now: Timestamp) -> Option<LoginAction> {
        let mut action = None;
        let p = theme::palette(ui);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    // Top-aligned like the official page; centred when the window has only a
                    // little more room than the stack; at the top (and scrolling) when less.
                    let top = ((ui.available_height() - self.content_height) / 2.0)
                        .clamp(16.0, TOP_SPACE);
                    let start = ui.cursor().min.y;
                    ui.add_space(top);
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
                    ui.add_space(40.0);
                    let card_width = CARD_WIDTH.min(ui.available_width() - 24.0).max(280.0);
                    let card = egui::Frame::new()
                        .fill(p.surface)
                        .corner_radius(CornerRadius::same(12))
                        .shadow(ui.visuals().window_shadow)
                        .inner_margin(egui::Margin::ZERO);
                    card.show(ui, |ui| {
                        ui.set_width(card_width);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let (header, _) = ui.allocate_exact_size(
                            vec2(card_width, CARD_HEADER),
                            egui::Sense::hover(),
                        );
                        ui.painter().text(
                            header.center(),
                            egui::Align2::CENTER_CENTER,
                            if state.password_form().is_some() {
                                t("password.title")
                            } else {
                                t("login.qr_button")
                            },
                            theme::semibold(16.0),
                            p.text,
                        );
                        ui.painter()
                            .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.add_space(41.0);
                        action = self.card_body(ui, state, now);
                        // The "Sign in with phone number" link takes most of the bottom margin.
                        let linked = matches!(state.session(), Session::QrLogin(_))
                            && state.password_form().is_none();
                        ui.add_space(if linked { 8.0 } else { 40.0 });
                    });
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new(t("login.unofficial"))
                            .size(12.0)
                            .color(p.text_secondary),
                    );
                    ui.add_space(24.0);
                    if let Some(chosen) = language_links(ui) {
                        action = Some(chosen);
                    }
                    ui.add_space(24.0);
                    self.content_height = ui.cursor().min.y - start - top;
                });
            });
        action
    }

    /// Under the card's header: the password form, or the QR code and its state.
    fn card_body(&mut self, ui: &mut Ui, state: &State, now: Timestamp) -> Option<LoginAction> {
        let mut action = None;
        match state.session() {
            Session::SignedOut | Session::QrLogin(_) if state.password_form().is_some() => {
                if let Some(form) = state.password_form() {
                    action = self.password.show(ui, form).map(LoginAction::Password);
                }
            }
            Session::SignedOut => {
                ui.label(t("login.scan_hint"));
                ui.add_space(12.0);
                if ui.add(primary_button(t("login.show_qr"))).clicked() {
                    action = Some(LoginAction::StartQr);
                }
            }
            Session::QrLogin(login) => {
                action = self.qr(ui, login, now);
                ui.add_space(8.0);
                if ui.link(t("password.title")).clicked() {
                    // A forgotten password is not kept from last time.
                    self.password = crate::password_ui::PasswordInput::default();
                    action = Some(LoginAction::OpenPassword);
                }
            }
            Session::SignedIn(account) => {
                ui.label(tf("login.signed_in_as", &[("name", &account.display_name)]));
            }
        }
        action
    }

    fn qr(&mut self, ui: &mut Ui, login: &QrLogin, now: Timestamp) -> Option<LoginAction> {
        let mut action = None;
        let dim = matches!(
            login.phase,
            QrPhase::Scanned { .. } | QrPhase::Expired | QrPhase::Failed { .. }
        );
        let p = theme::palette(ui);
        // The QR code sits in a white, bordered, rounded frame (white in both themes, so it
        // scans), with the state's captions under it inside the frame.
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(egui::Stroke::new(1.0, p.divider))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::same(11))
            .show(ui, |ui| {
                ui.set_width(QR_SIDE);
                ui.set_min_height(QR_FRAME_HEIGHT - 2.0 * QR_PADDING - 2.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.visuals_mut().override_text_color = Some(Color32::from_rgb(0x1b, 0x2a, 0x41));
                match (&login.image, self.texture_for(ui, login)) {
                    (Some(_), Some(Ok(texture))) => {
                        let tint = if dim {
                            Color32::from_white_alpha(60)
                        } else {
                            Color32::WHITE
                        };
                        ui.add(
                            egui::Image::new(&texture)
                                .fit_to_exact_size(vec2(QR_SIDE, QR_SIDE))
                                .tint(tint),
                        );
                    }
                    (Some(_), Some(Err(e))) => {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(QR_SIDE, QR_SIDE), egui::Sense::hover());
                        ui.put(rect, egui::Label::new(RichText::new(e).color(p.error)));
                    }
                    _ => {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(QR_SIDE, QR_SIDE), egui::Sense::hover());
                        ui.put(rect, egui::Spinner::new().color(theme::LIGHT.primary));
                    }
                }
                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    match &login.phase {
                        QrPhase::Requesting => {
                            ui.label(t("login.requesting"));
                        }
                        QrPhase::Waiting { expires_at } => {
                            ui.label(t("login.open_zalo"));
                            if let Some(expires_at) = expires_at {
                                let left = (expires_at.millis() - now.millis()).max(0) / 1000;
                                ui.label(
                                    RichText::new(tf("login.expires", &[("n", &left.to_string())]))
                                        .weak(),
                                );
                                ui.ctx().request_repaint_after(Duration::from_secs(1));
                            }
                            if let Some(saver) = QR_SAVER.get() {
                                save_qr_row(ui, saver, login, &mut self.qr_saved);
                            }
                        }
                        QrPhase::Scanned { display_name, .. } => {
                            ui.label(
                                RichText::new(tf("login.scanned_by", &[("name", display_name)]))
                                    .strong(),
                            );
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
                });
            });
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
