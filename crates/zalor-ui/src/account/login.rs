//! QR login screen (docs/ui-reference.md §2 S1): the zalor icon and wordmark above
//! a card with the QR code in a frame and the login state under it.

use crate::components::scroll::finger_scroll;
use crate::i18n::{Lang, t, tf};
use crate::switcher;
use crate::tokens::{pad, radius, text};
use std::time::Duration;

use egui::{Align, CornerRadius, Layout, RichText, TextureHandle, TextureOptions, Ui, vec2};
use zalor_model::{QrLogin, QrPhase, Session, State, Timestamp};

use crate::components::button::Button;
use crate::components::radio::Radio;
use crate::tokens::space;
use crate::{brand, qr, theme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginAction {
    /// Request a (new) QR code.
    StartQr,
    /// Go to an account remembered on this computer.
    Account(zalor_model::AccountsCommand),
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
    let current = crate::i18n::language();
    let tabs = [Lang::ALL[1], Lang::ALL[0]];
    let mut action = None;
    // A click on the current one is reported too: the choice is then stored.
    let mut row = |ui: &mut Ui| {
        for lang in tabs {
            let id = egui::Id::NULL.with(("login-lang", lang.code()));
            if Radio::new(id, lang == current, lang.native_name())
                .show(ui)
                .clicked()
            {
                action = Some(LoginAction::SetLanguage(lang));
            }
            ui.add_space(space::L);
        }
    };
    let width = LANGUAGES_WIDTH.min(ui.available_width());
    ui.allocate_ui_with_layout(
        vec2(width, 0.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            row(ui);
        },
    );
    action
}

/// About what the two language choices take.
const LANGUAGES_WIDTH: f32 = 220.0;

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
    ui.add_space(space::XS);
    if Button::primary(t("login.save_qr")).show(ui).clicked() {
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
            crate::components::note::error(ui, t("login.qr_save_failed"));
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
        let scrolled = egui::ScrollArea::vertical()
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
                        ui.add_space(space::XS);
                        ui.label(
                            RichText::new("zalor")
                                .font(theme::semibold(32.0))
                                .color(p.text),
                        );
                    });
                    ui.add_space(space::M);
                    ui.label(
                        RichText::new(t("login.title"))
                            .size(crate::theme::scaled(text::SUBTITLE))
                            .color(p.text_secondary),
                    );
                    ui.add_space(40.0);
                    let card_width = CARD_WIDTH
                        .min(ui.available_width() - 24.0)
                        .max(280.0)
                        .min(ui.available_width());
                    let card = egui::Frame::new()
                        .fill(p.surface)
                        .corner_radius(CornerRadius::same(radius::LARGE))
                        .shadow(ui.visuals().window_shadow)
                        .inner_margin(egui::Margin::ZERO);
                    card.show(ui, |ui| {
                        ui.set_width(card_width);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let title = if state.password_form().is_some() {
                            t("password.title")
                        } else {
                            t("login.qr_button")
                        };
                        // Centred, and over two lines when enlarged text needs them.
                        let mut job = egui::text::LayoutJob::simple(
                            title.to_owned(),
                            theme::semibold(text::TITLE),
                            p.text,
                            card_width - 2.0 * space::L,
                        );
                        job.halign = egui::Align::Center;
                        let title = ui.painter().layout_job(job);
                        let (header, _) = ui.allocate_exact_size(
                            vec2(card_width, CARD_HEADER.max(title.size().y + 2.0 * space::L)),
                            egui::Sense::hover(),
                        );
                        let at = header.center()
                            - egui::vec2(title.rect.center().x, title.size().y / 2.0);
                        ui.painter().galley(at, title, p.text);
                        ui.painter()
                            .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));
                        ui.spacing_mut().item_spacing.y = space::XS;
                        ui.add_space(41.0);
                        action = self.card_body(ui, state, now);
                        // The "Sign in with phone number" link takes most of the bottom margin.
                        let linked = matches!(state.session(), Session::QrLogin(_))
                            && state.password_form().is_none();
                        ui.add_space(if linked { space::M } else { 40.0 });
                    });
                    ui.add_space(space::XL);
                    ui.label(
                        RichText::new(t("login.unofficial"))
                            .size(crate::theme::scaled(text::CAPTION))
                            .color(p.text_secondary),
                    );
                    if !state.other_accounts().is_empty() {
                        ui.add_space(space::L);
                        // As wide as the card, and off the window's edges like it.
                        let width = (ui.available_width() - 2.0 * space::M).min(380.0);
                        ui.allocate_ui(vec2(width, 0.0), |ui| {
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                if let Some(asked) =
                                    switcher::show(ui, state, switcher::Place::Plain)
                                {
                                    action = Some(LoginAction::Account(asked));
                                }
                            });
                        });
                    }
                    ui.add_space(space::XXL);
                    if let Some(chosen) = language_links(ui) {
                        action = Some(chosen);
                    }
                    ui.add_space(space::XXL);
                    self.content_height = ui.cursor().min.y - start - top;
                });
            });
        finger_scroll(ui, &scrolled);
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
                ui.add_space(space::L);
                if Button::primary(t("login.show_qr")).show(ui).clicked() {
                    action = Some(LoginAction::StartQr);
                }
            }
            Session::QrLogin(login) => {
                action = self.qr(ui, login, now);
                ui.add_space(space::M);
                if Button::text(t("password.title")).show(ui).clicked() {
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
            .fill(theme::LIGHT.surface)
            .stroke(egui::Stroke::new(1.0, p.divider))
            .corner_radius(CornerRadius::same(radius::CARD))
            .inner_margin(egui::Margin::same(pad::L))
            .show(ui, |ui| {
                ui.set_width(QR_SIDE);
                ui.set_min_height(QR_FRAME_HEIGHT - 2.0 * QR_PADDING - 2.0);
                ui.spacing_mut().item_spacing.y = space::XS;
                ui.visuals_mut().override_text_color = Some(theme::LIGHT.text);
                match (&login.image, self.texture_for(ui, login)) {
                    (Some(_), Some(Ok(texture))) => {
                        let tint = if dim {
                            crate::tokens::overlay::FILL_HOVER
                        } else {
                            crate::tokens::overlay::UNTINTED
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
                        ui.put(
                            rect,
                            egui::Spinner::new().color(theme::palette_in(ui.ctx(), false).primary),
                        );
                    }
                }
                ui.add_space(space::XS);
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = space::XXS;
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
                                        // The card is light in both themes.
                                        .color(theme::LIGHT.text_secondary),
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
                            if Button::primary(t("login.new_code")).show(ui).clicked() {
                                action = Some(LoginAction::StartQr);
                            }
                        }
                        QrPhase::Failed { reason } => {
                            crate::components::note::error(ui, reason);
                            if Button::primary(t("login.try_again")).show(ui).clicked() {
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
