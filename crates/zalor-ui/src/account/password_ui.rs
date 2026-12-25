//! The "Sign in with phone number" form of the login card: phone, password, the captcha the
//! user reads, and the security question when the server asks one.

use egui::{TextureHandle, TextureOptions, Ui, vec2};
use zalor_model::{
    PasswordCommand, PasswordForm, QrImage, ResetStep, Secret, SecurityQuestion, SignIn,
};

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::text_field::{FieldStyle, TextField};
use crate::i18n::{t, tf};
use crate::tokens::space;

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
        ui.spacing_mut().item_spacing.y = space::M;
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
            crate::components::note::error(ui, error);
        }
        if Button::text(t("password.back")).show(ui).clicked() {
            action = Some(PasswordAction::Back);
        }
        action
    }

    /// The question and its choices. Returns whether enough of them are picked.
    fn choices(&mut self, ui: &mut Ui, q: &SecurityQuestion) -> bool {
        ui.label(&q.content);
        crate::components::note::muted(
            ui,
            tf("password.pick", &[("n", &q.answer_type.to_string())]),
        );
        for choice in &q.choices {
            let on = self.picked.contains(&choice.value);
            let label = if choice.title.is_empty() {
                &choice.value
            } else {
                &choice.title
            };
            let id = ui.scope_id().with(("answer", &choice.value));
            if Checkbox::new(id, on, label).show_row(ui, None).clicked() {
                if on {
                    self.picked.remove(&choice.value);
                } else {
                    self.picked.insert(choice.value.clone());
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
        Button::primary(t("password.confirm"))
            .enabled(enough && !form.busy)
            .show(ui)
            .clicked()
            .then(|| self.sign_in("", Some(q)))
    }

    fn phone_row(&mut self, ui: &mut Ui, width: f32) {
        let height = crate::input_mode::target(ui.ctx(), crate::tokens::size::CONTROL);
        ui.allocate_ui_with_layout(
            vec2(width, height),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                TextField::new("password-country", &mut self.iso)
                    .name(t("password.country"))
                    .char_limit(2)
                    .kind(crate::keyboard::Kind::Code)
                    .style(FieldStyle::Filled)
                    .width(COUNTRY_WIDTH)
                    .show(ui)
                    .on_hover_text(t("password.country"));
                field(&mut self.phone, "password-phone", "password.phone")
                    .kind(crate::keyboard::Kind::Phone)
                    .show(ui);
            },
        );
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
        if Button::text(t("password.reload")).show(ui).clicked() {
            *action = Some(PasswordAction::ReloadCaptcha);
        }
        let entered = field(&mut self.captcha, "password-captcha", "password.captcha")
            .kind(crate::keyboard::Kind::Code)
            .width(width)
            .show(ui);
        crate::components::text_field::entered(ui, &entered)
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
        field(&mut self.password, "password-password", "password.password")
            .password()
            .width(width)
            .show(ui);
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
        if Button::text(t("password.forgot")).show(ui).clicked() {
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
        let entered = field(&mut self.code, "password-code", "password.code")
            .kind(crate::keyboard::Kind::Number)
            .width(width)
            .show(ui);
        let pressed = crate::components::text_field::entered(ui, &entered);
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
            field(value, hint, hint).password().width(width).show(ui);
        }
        if !self.again.is_empty() && self.again != self.new_password {
            crate::components::note::muted(ui, t("password.mismatch"));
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

/// How wide the country code's field is.
const COUNTRY_WIDTH: f32 = 64.0;

/// One field of the form, hinted by the translation of `hint`.
fn field<'a>(value: &'a mut String, id: &'a str, hint: &'static str) -> TextField<'a> {
    TextField::new(id, value)
        .hint(t(hint))
        .style(FieldStyle::Filled)
}

/// A button that Enter (`pressed`) stands for, both only when `ready`.
fn submit(ui: &mut Ui, label: &str, ready: bool, pressed: bool) -> bool {
    Button::primary(label).enabled(ready).show(ui).clicked() || (pressed && ready)
}
