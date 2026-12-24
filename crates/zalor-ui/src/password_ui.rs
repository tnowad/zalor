//! The "Sign in with phone number" form of the login card: phone, password, the captcha the
//! user reads, and the security question when the server asks one.

use egui::{TextEdit, TextureHandle, TextureOptions, Ui, vec2};
use zalor_model::{PasswordForm, QrImage, Secret, SecurityQuestion, SignIn};

use crate::i18n::{t, tf};
use crate::login::primary_button;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordAction {
    Back,
    ReloadCaptcha,
    SignIn(Box<SignIn>),
}

pub(crate) struct PasswordInput {
    phone: String,
    iso: String,
    password: String,
    captcha: String,
    picked: std::collections::BTreeSet<String>,
    /// The texture of captcha generation `.0`.
    texture: Option<(u64, Option<TextureHandle>)>,
}

impl Default for PasswordInput {
    fn default() -> Self {
        Self {
            phone: String::new(),
            iso: "VN".into(),
            password: String::new(),
            captcha: String::new(),
            picked: std::collections::BTreeSet::new(),
            texture: None,
        }
    }
}

impl PasswordInput {
    fn request(&self, captcha_token: &str, question: Option<&SecurityQuestion>) -> SignIn {
        SignIn {
            phone: self.phone.trim().to_owned(),
            iso: self.iso.trim().to_ascii_uppercase(),
            password: Secret(self.password.clone()),
            captcha: if question.is_some() {
                String::new()
            } else {
                self.captcha.trim().to_owned()
            },
            captcha_token: if question.is_some() {
                String::new()
            } else {
                captcha_token.to_owned()
            },
            answer: question.map(|q| (self.picked.iter().cloned().collect(), q.clone())),
        }
    }

    /// PC's rule: 6 digits, 3 characters of password and a captcha.
    fn complete(&self) -> bool {
        self.phone.trim().len() >= 6 && self.password.len() >= 3 && !self.captcha.trim().is_empty()
    }

    fn captcha_picture(&mut self, ui: &Ui, form: &PasswordForm) -> Option<TextureHandle> {
        let (png, _) = form.captcha.as_ref()?;
        if self
            .texture
            .as_ref()
            .is_none_or(|(g, _)| *g != form.generation)
        {
            let texture = crate::qr::to_color_image(&QrImage::Png(png.clone()))
                .ok()
                .and_then(|pixels| {
                    crate::texture::load(ui.ctx(), "zalor-captcha", pixels, TextureOptions::LINEAR)
                });
            self.texture = Some((form.generation, texture));
            // What was typed belongs to the previous picture.
            self.captcha.clear();
        }
        self.texture.as_ref()?.1.clone()
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, form: &PasswordForm) -> Option<PasswordAction> {
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 8.0;
        let width = 260.0_f32.min(ui.available_width() - 24.0);
        let token = form.captcha.as_ref().map_or("", |(_, t)| t.as_str());
        if let Some(q) = &form.question {
            ui.label(&q.content);
            ui.weak(tf("password.pick", &[("n", &q.answer_type.to_string())]));
            for choice in &q.choices {
                let mut on = self.picked.contains(&choice.value);
                let label = if choice.title.is_empty() {
                    &choice.value
                } else {
                    &choice.title
                };
                if ui.checkbox(&mut on, label).changed() {
                    if on {
                        self.picked.insert(choice.value.clone());
                    } else {
                        self.picked.remove(&choice.value);
                    }
                }
                if !choice.thumb.is_empty() {
                    ui.hyperlink_to(t("password.picture"), &choice.thumb);
                }
            }
            let enough = i64::try_from(self.picked.len()).is_ok_and(|n| n == q.answer_type.max(1));
            if ui
                .add_enabled(enough && !form.busy, primary_button(t("password.confirm")))
                .clicked()
            {
                action = Some(PasswordAction::SignIn(Box::new(
                    self.request(token, Some(q)),
                )));
            }
        } else {
            self.picked.clear();
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - width).max(0.0) / 2.0);
                ui.add(
                    TextEdit::singleline(&mut self.iso)
                        .desired_width(34.0)
                        .char_limit(2),
                )
                .on_hover_text(t("password.country"));
                ui.add(
                    TextEdit::singleline(&mut self.phone)
                        .desired_width(width - 58.0)
                        .hint_text(t("password.phone")),
                );
            });
            ui.add(
                TextEdit::singleline(&mut self.password)
                    .password(true)
                    .desired_width(width)
                    .hint_text(t("password.password")),
            );
            match self.captcha_picture(ui, form) {
                Some(texture) => {
                    let size = texture.size_vec2();
                    let scale = (width / size.x.max(1.0)).min(60.0 / size.y.max(1.0));
                    ui.add(egui::Image::new(&texture).fit_to_exact_size(size * scale));
                }
                None => {
                    ui.add_sized(vec2(width, 40.0), egui::Spinner::new());
                }
            }
            if ui.small_button(t("password.reload")).clicked() {
                action = Some(PasswordAction::ReloadCaptcha);
            }
            let entered = ui.add(
                TextEdit::singleline(&mut self.captcha)
                    .desired_width(width)
                    .hint_text(t("password.captcha")),
            );
            let ready = self.complete() && !form.busy && !token.is_empty();
            let pressed = entered.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui
                .add_enabled(ready, primary_button(t("password.sign_in")))
                .clicked())
                || (pressed && ready)
            {
                action = Some(PasswordAction::SignIn(Box::new(self.request(token, None))));
            }
        }
        if form.busy {
            ui.spinner();
        }
        if let Some(error) = &form.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if ui.link(t("password.back")).clicked() {
            action = Some(PasswordAction::Back);
        }
        action
    }
}
