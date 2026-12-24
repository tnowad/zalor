//! The "Sign in with phone number" form of the login card: phone, password, the captcha the
//! user reads, and the security question when the server asks one.

use egui::{TextEdit, TextureHandle, TextureOptions, Ui, vec2};
use zalor_model::{
    PasswordCommand, PasswordForm, QrImage, ResetStep, Secret, SecurityQuestion, SignIn,
};

use crate::i18n::{t, tf};
use crate::login::primary_button;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordAction {
    Back,
    ReloadCaptcha,
    Forgot,
    Submit(Box<PasswordCommand>),
}

pub(crate) struct PasswordInput {
    phone: String,
    iso: String,
    password: String,
    captcha: String,
    code: String,
    new_password: String,
    again: String,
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
            code: String::new(),
            new_password: String::new(),
            again: String::new(),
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

    fn sign_in(&self, token: &str, question: Option<&SecurityQuestion>) -> PasswordAction {
        PasswordAction::Submit(Box::new(PasswordCommand::SignIn(Box::new(
            self.request(token, question),
        ))))
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, form: &PasswordForm) -> Option<PasswordAction> {
        ui.spacing_mut().item_spacing.y = 8.0;
        let width = 260.0_f32.min(ui.available_width() - 24.0);
        let mut action = match (form.reset, &form.question) {
            (None, Some(q)) => self.question_page(ui, form, q),
            (None, None) => self.sign_in_page(ui, form, width),
            (Some(ResetStep::Phone), _) => self.reset_phone_page(ui, form, width),
            (Some(ResetStep::Code), _) => self.code_page(ui, form, width),
            (Some(ResetStep::NewPassword), q) => {
                self.new_password_page(ui, form, q.as_ref(), width)
            }
        };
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

    /// The question and its choices. Returns whether enough of them are picked.
    fn choices(&mut self, ui: &mut Ui, q: &SecurityQuestion) -> bool {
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
        i64::try_from(self.picked.len()).is_ok_and(|n| n == q.answer_type.max(1))
    }

    fn question_page(
        &mut self,
        ui: &mut Ui,
        form: &PasswordForm,
        q: &SecurityQuestion,
    ) -> Option<PasswordAction> {
        let enough = self.choices(ui, q);
        ui.add_enabled(enough && !form.busy, primary_button(t("password.confirm")))
            .clicked()
            .then(|| self.sign_in("", Some(q)))
    }

    fn phone_row(&mut self, ui: &mut Ui, width: f32) {
        ui.horizontal(|ui| {
            ui.add_space((ui.available_width() - width).max(0.0) / 2.0);
            let iso = ui.add(
                TextEdit::singleline(&mut self.iso)
                    .desired_width(34.0)
                    .char_limit(2),
            );
            crate::keyboard::set(&iso, crate::keyboard::Kind::Code);
            iso.on_hover_text(t("password.country"));
            let field = ui.add(
                TextEdit::singleline(&mut self.phone)
                    .desired_width(width - 58.0)
                    .hint_text(t("password.phone")),
            );
            crate::keyboard::set(&field, crate::keyboard::Kind::Phone);
        });
    }

    /// The captcha picture and the field for its text. Returns whether Enter was pressed there.
    fn captcha_row(
        &mut self,
        ui: &mut Ui,
        form: &PasswordForm,
        width: f32,
        action: &mut Option<PasswordAction>,
    ) -> bool {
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
            *action = Some(PasswordAction::ReloadCaptcha);
        }
        let entered = ui.add(
            TextEdit::singleline(&mut self.captcha)
                .desired_width(width)
                .hint_text(t("password.captcha")),
        );
        crate::keyboard::set(&entered, crate::keyboard::Kind::Code);
        entered.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    }

    fn sign_in_page(
        &mut self,
        ui: &mut Ui,
        form: &PasswordForm,
        width: f32,
    ) -> Option<PasswordAction> {
        let mut action = None;
        let token = form.captcha.as_ref().map_or("", |(_, t)| t.as_str());
        self.picked.clear();
        self.phone_row(ui, width);
        ui.add(
            TextEdit::singleline(&mut self.password)
                .password(true)
                .desired_width(width)
                .hint_text(t("password.password")),
        );
        let pressed = self.captcha_row(ui, form, width, &mut action);
        // PC's rule: 6 digits, 3 characters of password and a captcha.
        let ready = self.phone.trim().len() >= 6
            && self.password.len() >= 3
            && !self.captcha.trim().is_empty()
            && !form.busy
            && !token.is_empty();
        if submit(ui, t("password.sign_in"), ready, pressed) {
            action = Some(self.sign_in(token, None));
        }
        if ui.link(t("password.forgot")).clicked() {
            action = Some(PasswordAction::Forgot);
        }
        action
    }

    fn reset_phone_page(
        &mut self,
        ui: &mut Ui,
        form: &PasswordForm,
        width: f32,
    ) -> Option<PasswordAction> {
        let mut action = None;
        let token = form.captcha.as_ref().map_or("", |(_, t)| t.as_str());
        self.phone_row(ui, width);
        let pressed = self.captcha_row(ui, form, width, &mut action);
        let ready = self.phone.trim().len() >= 6
            && !self.captcha.trim().is_empty()
            && !form.busy
            && !token.is_empty();
        if submit(ui, t("password.send_code"), ready, pressed) {
            action = Some(PasswordAction::Submit(Box::new(
                PasswordCommand::SendCode {
                    phone: self.phone.trim().to_owned(),
                    iso: self.iso.trim().to_ascii_uppercase(),
                    captcha: self.captcha.trim().to_owned(),
                    captcha_token: token.to_owned(),
                },
            )));
        }
        action
    }

    fn code_page(
        &mut self,
        ui: &mut Ui,
        form: &PasswordForm,
        width: f32,
    ) -> Option<PasswordAction> {
        ui.label(t("password.code_sent"));
        let entered = ui.add(
            TextEdit::singleline(&mut self.code)
                .desired_width(width)
                .hint_text(t("password.code")),
        );
        crate::keyboard::set(&entered, crate::keyboard::Kind::Number);
        let pressed = entered.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ready = self.code.trim().len() >= 4 && !form.busy;
        submit(ui, t("password.confirm"), ready, pressed).then(|| {
            PasswordAction::Submit(Box::new(PasswordCommand::CheckCode {
                code: self.code.trim().to_owned(),
            }))
        })
    }

    fn new_password_page(
        &mut self,
        ui: &mut Ui,
        form: &PasswordForm,
        question: Option<&SecurityQuestion>,
        width: f32,
    ) -> Option<PasswordAction> {
        let answered = question.is_none_or(|q| self.choices(ui, q));
        for (value, hint) in [
            (&mut self.new_password, "password.new"),
            (&mut self.again, "password.again"),
        ] {
            ui.add(
                TextEdit::singleline(value)
                    .password(true)
                    .desired_width(width)
                    .hint_text(t(hint)),
            );
        }
        if !self.again.is_empty() && self.again != self.new_password {
            ui.weak(t("password.mismatch"));
        }
        let ready = answered && self.new_password.len() >= 3 && self.again == self.new_password;
        submit(ui, t("password.set"), ready && !form.busy, false).then(|| {
            PasswordAction::Submit(Box::new(PasswordCommand::NewPassword {
                password: Secret(self.new_password.clone()),
                answer: question.map(|q| (self.picked.iter().cloned().collect(), q.clone())),
            }))
        })
    }
}

/// A button that Enter (`pressed`) stands for, both only when `ready`.
fn submit(ui: &mut Ui, label: &str, ready: bool, pressed: bool) -> bool {
    ui.add_enabled(ready, primary_button(label)).clicked() || (pressed && ready)
}
