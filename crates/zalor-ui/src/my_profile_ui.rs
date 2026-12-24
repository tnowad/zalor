//! Editing the account's own profile (`docs/re/my-profile.md`): the "Edit Profile" dialog (name,
//! gender, birthday), the avatar picker with its crop, and the online / busy switch.
//!
//! After the PC client's `UPDATE_PROFILE` modal (`_handleSubmit`), `CHANGE_AVT` (`useImagePicker`,
//! `useSubmitImage`) and the avatar menu (`onChangeMode`). Other parts of the UI ask for a dialog
//! with [`request`] (a small bus on the egui context); the app calls [`MyProfileUi::show`] once
//! per frame.

// Picture sides and pixel offsets, far below 2^23.
#![allow(clippy::cast_precision_loss)]

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use chrono::Datelike;
use egui::{
    Align, Color32, Context, Id, Layout, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, Ui,
    vec2,
};
use zalor_model::my_profile::{
    AvatarProblem, MIN_BIRTH_YEAR, check_avatar, days_in, max_birth_year,
};
use zalor_model::{Crop, Date, EditFailure, EditProblem, Gender, ProfileEdit, State, UserMode};

use crate::attach::pick::{self, PickKind};
use crate::i18n::t;
use crate::model::ModelCore;
use crate::{modal, theme};

/// A dialog somebody asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    EditProfile,
    ChangeAvatar,
    /// The earlier profile pictures.
    AvatarHistory,
}

const BUS: &str = "zalor-my-profile-requests";

/// Asks [`MyProfileUi`] to open a dialog.
pub fn request(ctx: &Context, request: Request) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Request>>(Id::NULL.with(BUS))
            .push(request);
    });
}

fn take_requests(ctx: &Context) -> Vec<Request> {
    ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<Request>>(Id::NULL.with(BUS))))
}

/// How long the success line stays up, in seconds.
const TOAST_SECS: f64 = 3.0;
/// The crop square's side on screen.
const CROP_SIDE: f32 = 320.0;
/// The farthest the crop zooms in.
const MAX_ZOOM: f32 = 4.0;
/// The preview picture is cut down to this side before it becomes a texture.
const PREVIEW_SIDE: u32 = 640;

/// The open dialogs.
#[derive(Default)]
pub struct MyProfileUi {
    edit: Option<EditDialog>,
    avatar: Option<AvatarDialog>,
    history: Option<crate::profile_media_ui::HistoryDialog>,
    /// Waiting for an earlier picture to become the current one: the count of saves before.
    reusing: Option<u32>,
    toast: Option<(String, f64)>,
}

impl MyProfileUi {
    /// One frame: opens what was asked for, draws the dialogs and sends what they ask.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        for r in take_requests(ctx) {
            if core.state().account().is_none() {
                continue;
            }
            match r {
                Request::EditProfile => self.edit = Some(EditDialog::new(core.state())),
                Request::AvatarHistory => {
                    self.history = Some(crate::profile_media_ui::HistoryDialog::default());
                    let command = core.state_mut().load_avatar_history(true);
                    core.dispatch_all(command);
                }
                Request::ChangeAvatar => {
                    self.avatar = Some(AvatarDialog::new(core.state().my_profile().avatar_saved()));
                }
            }
        }
        if core.state().account().is_none() {
            self.edit = None;
            self.avatar = None;
            self.history = None;
            self.reusing = None;
        }
        let now = ctx.input(|i| i.time);
        if let Some(text) = self.show_edit(ctx, core) {
            self.toast = Some((text, now + TOAST_SECS));
        }
        if let Some(text) = self.show_avatar(ctx, core) {
            self.toast = Some((text, now + TOAST_SECS));
        }
        if let Some(dialog) = &mut self.history {
            let saved = core.state().my_profile().avatar_saved();
            if !dialog.show(ctx, core) {
                if core.state().my_profile().saving() {
                    self.reusing = Some(saved);
                }
                self.history = None;
            }
        }
        if let Some(before) = self.reusing {
            if core.state().my_profile().avatar_saved() != before {
                self.reusing = None;
                self.toast = Some((t("myprofile.avatar_changed").to_owned(), now + TOAST_SECS));
            } else if core.state().my_profile().failure().is_some() {
                self.reusing = None;
                core.state_mut().my_profile_mut().clear_failure();
                self.toast = Some((t("myprofile.avatar_failed").to_owned(), now + TOAST_SECS));
            }
        }
        if core.state_mut().my_profile_mut().take_mode_failed() {
            self.toast = Some((t("myprofile.mode_failed").to_owned(), now + TOAST_SECS));
        }
        self.show_toast(ctx, now);
    }

    fn show_toast(&mut self, ctx: &Context, now: f64) {
        let Some((text, until)) = &self.toast else {
            return;
        };
        if now >= *until {
            self.toast = None;
            return;
        }
        let text = text.clone();
        egui::Area::new(Id::NULL.with("zalor-my-profile-toast"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -48.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(text);
                });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }

    fn show_edit(&mut self, ctx: &Context, core: &mut ModelCore) -> Option<String> {
        let dialog = self.edit.as_mut()?;
        let state = core.state();
        if state.my_profile().saved() != dialog.baseline {
            self.edit = None;
            return Some(t("myprofile.updated").to_owned());
        }
        if dialog.sent
            && let Some(failure) = state.my_profile().failure()
        {
            dialog.sent = false;
            dialog.failure = Some(failure);
            core.state_mut().my_profile_mut().clear_failure();
        }
        let saving = core.state().my_profile().saving();
        let (out, closed) = modal::show(
            ctx,
            "zalor-edit-profile",
            t("myprofile.edit_title"),
            400.0,
            true,
            |ui| dialog.body(ui, saving),
        );
        let mut close = out.close;
        if closed {
            if dialog.dirty() && !dialog.confirm {
                dialog.confirm = true;
            } else {
                close = true;
            }
        }
        if out.save {
            match dialog.submit(core.state_mut()) {
                Some(command) => core.dispatch(command),
                None => dialog.confirm = false,
            }
        }
        if close {
            self.edit = None;
        }
        None
    }

    fn show_avatar(&mut self, ctx: &Context, core: &mut ModelCore) -> Option<String> {
        let dialog = self.avatar.as_mut()?;
        let state = core.state();
        if state.my_profile().avatar_saved() != dialog.baseline {
            self.avatar = None;
            return Some(t("myprofile.avatar_changed").to_owned());
        }
        if dialog.sent
            && let Some(failure) = state.my_profile().failure()
        {
            dialog.sent = false;
            dialog.error = Some(avatar_failure_text(failure));
            core.state_mut().my_profile_mut().clear_failure();
        }
        dialog.poll(ctx);
        if dialog.finished_without_picture() {
            self.avatar = None;
            return None;
        }
        let saving = core.state().my_profile().saving();
        let (out, closed) = modal::show(
            ctx,
            "zalor-avatar",
            t("myprofile.avatar_title"),
            400.0,
            true,
            |ui| dialog.body(ui, ctx, saving),
        );
        if let Some((file, crop)) = out.send {
            let command = core.state_mut().set_my_avatar(file, crop);
            core.dispatch(command);
            dialog.sent = true;
            dialog.error = None;
        }
        if out.choose {
            dialog.choose();
        }
        if closed || out.cancel {
            self.avatar = None;
        }
        None
    }
}

/// The dialog's wording for a failed upload.
fn avatar_failure_text(failure: EditFailure) -> String {
    match failure {
        EditFailure::AvatarFileTooSmall => t("myprofile.avatar_small_file"),
        EditFailure::AvatarPictureTooSmall => t("myprofile.avatar_small_picture"),
        EditFailure::Network => t("myprofile.err_network"),
        _ => t("myprofile.avatar_failed"),
    }
    .to_owned()
}

fn problem_text(problem: AvatarProblem) -> &'static str {
    match problem {
        AvatarProblem::TooSmallFile => t("myprofile.avatar_small_file"),
        AvatarProblem::TooSmallPicture => t("myprofile.avatar_small_picture"),
        AvatarProblem::TooLargeFile => t("myprofile.avatar_failed"),
    }
}

// ---- the edit dialog -------------------------------------------------------------------------

/// What the edit dialog's frame asks for.
#[derive(Default)]
struct EditOut {
    save: bool,
    close: bool,
}

struct EditDialog {
    name: String,
    gender: Option<Gender>,
    day: u8,
    month: u8,
    year: i32,
    /// What the dialog opened with, to tell whether anything changed.
    initial: (String, Option<Gender>, u8, u8, i32),
    problem: Option<EditProblem>,
    failure: Option<EditFailure>,
    /// "Do you want to save?" is up.
    confirm: bool,
    sent: bool,
    baseline: u32,
}

impl EditDialog {
    fn new(state: &State) -> Self {
        let name = state
            .account()
            .map(|a| a.display_name.clone())
            .unwrap_or_default();
        let mine = state.my_profile().profile();
        let (day, month, year) = mine
            .birthday
            .map_or((0, 0, 0), |b| (b.day, b.month, b.year.map_or(0, i32::from)));
        Self {
            initial: (name.clone(), mine.gender, day, month, year),
            name,
            gender: mine.gender,
            day,
            month,
            year,
            problem: None,
            failure: None,
            confirm: false,
            sent: false,
            baseline: state.my_profile().saved(),
        }
    }

    fn current(&self) -> (String, Option<Gender>, u8, u8, i32) {
        (
            self.name.clone(),
            self.gender,
            self.day,
            self.month,
            self.year,
        )
    }

    /// Something was changed and the name is not empty (`enableConfirm`).
    fn dirty(&self) -> bool {
        self.current() != self.initial
    }

    fn can_save(&self) -> bool {
        self.dirty()
            && !zalor_model::my_profile::clean_name(&self.name)
                .trim()
                .is_empty()
    }

    fn edit(&self) -> ProfileEdit {
        ProfileEdit {
            name: self.name.clone(),
            gender: self.gender,
            birthday: (self.day != 0 && self.month != 0 && self.year != 0)
                .then(|| Date::new(self.year, self.month, self.day)),
        }
    }

    /// Checks the edit as the PC modal does and returns the request.
    fn submit(&mut self, state: &mut State) -> Option<zalor_model::Command> {
        self.failure = None;
        match state.update_my_profile(self.edit(), today()) {
            Ok(command) => {
                self.problem = None;
                self.sent = true;
                Some(command)
            }
            Err(problem) => {
                self.problem = Some(problem);
                None
            }
        }
    }

    fn name_error(&self) -> Option<&'static str> {
        match (self.problem, self.failure) {
            (Some(EditProblem::NameMissing), _) => Some(t("myprofile.err_name_required")),
            (_, Some(EditFailure::Name)) => Some(t("myprofile.err_name")),
            _ => None,
        }
    }

    fn gender_error(&self) -> Option<&'static str> {
        (self.problem == Some(EditProblem::GenderMissing)).then(|| t("myprofile.err_gender"))
    }

    fn birthday_error(&self) -> Option<&'static str> {
        (self.problem == Some(EditProblem::BirthdayInvalid)
            || self.failure == Some(EditFailure::Birthday))
        .then(|| t("myprofile.err_birthday"))
    }

    fn general_error(&self) -> Option<&'static str> {
        match self.failure? {
            EditFailure::Data => Some(t("myprofile.err_data")),
            EditFailure::Network => Some(t("myprofile.err_network")),
            EditFailure::Other
            | EditFailure::AvatarUpload
            | EditFailure::AvatarFileTooSmall
            | EditFailure::AvatarPictureTooSmall => Some(t("myprofile.err_other")),
            EditFailure::Name | EditFailure::Birthday => None,
        }
    }

    #[allow(clippy::too_many_lines, reason = "one form, top to bottom")]
    fn body(&mut self, ui: &mut Ui, saving: bool) -> EditOut {
        let p = theme::palette(ui);
        let mut out = EditOut::default();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if self.confirm {
                    ui.label(
                        RichText::new(t("myprofile.save_ask"))
                            .size(15.0)
                            .color(p.text),
                    );
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        #[allow(clippy::too_many_lines)]
                        if ui
                            .add_enabled(
                                !saving,
                                egui::Button::new(
                                    RichText::new(t("myprofile.yes")).color(p.on_primary),
                                )
                                .fill(p.primary),
                            )
                            .clicked()
                        {
                            out.save = true;
                        }
                        if ui.button(t("myprofile.no")).clicked() {
                            out.close = true;
                        }
                    });
                    return;
                }
                if let Some(e) = self.general_error() {
                    ui.label(RichText::new(e).color(p.error));
                }
                label(ui, t("myprofile.display_name"));
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.name)
                        .hint_text(t("myprofile.name_hint"))
                        .desired_width(ui.available_width()),
                );
                if response.changed() {
                    self.name = zalor_model::my_profile::clean_name(&self.name);
                    self.problem = None;
                    self.failure = None;
                }
                match self.name_error() {
                    Some(e) => ui.label(RichText::new(e).size(12.0).color(p.error)),
                    None => ui.label(
                        RichText::new(t("myprofile.name_rules"))
                            .size(12.0)
                            .color(p.text_secondary),
                    ),
                };
                ui.add_space(8.0);
                ui.label(
                    RichText::new(t("myprofile.personal"))
                        .font(theme::semibold(15.0))
                        .color(p.text),
                );
                label(ui, t("myprofile.gender"));
                ui.horizontal(|ui| {
                    for (g, key) in [
                        (Gender::Male, "myprofile.male"),
                        (Gender::Female, "myprofile.female"),
                    ] {
                        if ui.radio(self.gender == Some(g), t(key)).clicked() {
                            self.gender = Some(g);
                            self.problem = None;
                        }
                        ui.add_space(24.0);
                    }
                });
                if let Some(e) = self.gender_error() {
                    ui.label(RichText::new(e).size(12.0).color(p.error));
                }
                label(ui, t("myprofile.birthday"));
                if self.date_row(ui) {
                    self.problem = None;
                    self.failure = None;
                }
                if let Some(e) = self.birthday_error() {
                    ui.label(RichText::new(e).size(12.0).color(p.error));
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button =
                        egui::Button::new(RichText::new(t("myprofile.update")).color(p.on_primary))
                            .fill(p.primary);
                    if ui.add_enabled(self.can_save() && !saving, button).clicked() {
                        out.save = true;
                    }
                    if ui.button(t("myprofile.cancel")).clicked() {
                        if self.dirty() {
                            self.confirm = true;
                        } else {
                            out.close = true;
                        }
                    }
                });
            });
        out
    }

    /// Day, month and year pickers. Returns whether one changed.
    fn date_row(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let max_year = max_birth_year(today());
        ui.horizontal(|ui| {
            let days = if self.year != 0 && self.month != 0 {
                days_in(self.year, self.month)
            } else {
                31
            };
            changed |= pick_number(
                ui,
                "zalor-dob-day",
                t("myprofile.day"),
                &mut self.day,
                1..=days,
            );
            changed |= pick_number(
                ui,
                "zalor-dob-month",
                t("myprofile.month"),
                &mut self.month,
                1..=12,
            );
            let mut year = self.year;
            egui::ComboBox::from_id_salt("zalor-dob-year")
                .width(90.0)
                .selected_text(if year == 0 {
                    t("myprofile.year").to_owned()
                } else {
                    year.to_string()
                })
                .show_ui(ui, |ui| {
                    for y in (MIN_BIRTH_YEAR..=max_year).rev() {
                        ui.selectable_value(&mut year, y, y.to_string());
                    }
                });
            if year != self.year {
                self.year = year;
                changed = true;
            }
            if self.year != 0 && self.month != 0 {
                // A day that the month does not have (31 February) becomes its last one.
                self.day = self.day.min(days_in(self.year, self.month));
            }
        });
        changed
    }
}

fn label(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui);
    ui.label(RichText::new(text).size(12.0).color(p.text_secondary));
}

/// A drop-down of `range`, showing `hint` while `value` is 0.
fn pick_number(
    ui: &mut Ui,
    id: &str,
    hint: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
) -> bool {
    let before = *value;
    egui::ComboBox::from_id_salt(id)
        .width(64.0)
        .selected_text(if *value == 0 {
            hint.to_owned()
        } else {
            value.to_string()
        })
        .show_ui(ui, |ui| {
            for n in range {
                ui.selectable_value(value, n, n.to_string());
            }
        });
    *value != before
}

/// Today's date, from the local clock.
fn today() -> Date {
    let now = chrono::Local::now();
    Date::new(
        now.year(),
        u8::try_from(now.month()).unwrap_or(1),
        u8::try_from(now.day()).unwrap_or(1),
    )
}

// ---- the avatar dialog -----------------------------------------------------------------------

/// A chosen picture, read and checked.
struct Loaded {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    preview: egui::ColorImage,
}

/// Why a chosen file is not used.
#[derive(Debug, PartialEq, Eq)]
enum LoadError {
    Problem(AvatarProblem),
    Unreadable,
}

/// Reads and checks the picture at `path`: its size first, then its pixels (`useImagePicker`).
fn load(path: &PathBuf) -> Result<Loaded, LoadError> {
    let bytes = std::fs::read(path).map_err(|_| LoadError::Unreadable)?;
    inspect(bytes)
}

fn inspect(bytes: Vec<u8>) -> Result<Loaded, LoadError> {
    let size = bytes.len() as u64;
    if let Some(p) = check_avatar(size, u32::MAX, u32::MAX) {
        return Err(LoadError::Problem(p));
    }
    let img = image::load_from_memory(&bytes).map_err(|_| LoadError::Unreadable)?;
    let (width, height) = (img.width(), img.height());
    if let Some(p) = check_avatar(size, width, height) {
        return Err(LoadError::Problem(p));
    }
    let small = img.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE).to_rgba8();
    let preview = egui::ColorImage::from_rgba_unmultiplied(
        [small.width() as usize, small.height() as usize],
        small.as_raw(),
    );
    Ok(Loaded {
        bytes,
        width,
        height,
        preview,
    })
}

#[derive(Default)]
struct AvatarOut {
    /// The picture and the square to keep: the user asked to upload.
    send: Option<(Vec<u8>, Crop)>,
    /// Pick another picture.
    choose: bool,
    cancel: bool,
}

struct AvatarDialog {
    pick: Option<Receiver<Vec<PathBuf>>>,
    load: Option<Receiver<Result<Loaded, LoadError>>>,
    picture: Option<(Loaded, Option<TextureHandle>)>,
    zoom: f32,
    cx: f32,
    cy: f32,
    error: Option<String>,
    sent: bool,
    baseline: u32,
    /// The file dialog was answered with nothing.
    cancelled: bool,
}

impl AvatarDialog {
    fn new(baseline: u32) -> Self {
        Self {
            pick: Some(pick::spawn_dialog(PickKind::Photos)),
            load: None,
            picture: None,
            zoom: 1.0,
            cx: 0.5,
            cy: 0.5,
            error: None,
            sent: false,
            baseline,
            cancelled: false,
        }
    }

    fn choose(&mut self) {
        if self.pick.is_none() && self.load.is_none() {
            self.pick = Some(pick::spawn_dialog(PickKind::Photos));
            self.cancelled = false;
        }
    }

    /// The file dialog was cancelled and there is no picture to show: nothing left to do.
    fn finished_without_picture(&self) -> bool {
        self.cancelled && self.picture.is_none() && self.error.is_none()
    }

    fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.pick
            && let Ok(paths) = rx.try_recv()
        {
            self.pick = None;
            match paths.into_iter().next() {
                Some(path) => {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let repaint = ctx.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(load(&path));
                        repaint.request_repaint();
                    });
                    self.load = Some(rx);
                }
                None => self.cancelled = true,
            }
        }
        if let Some(rx) = &self.load
            && let Ok(result) = rx.try_recv()
        {
            self.load = None;
            match result {
                Ok(loaded) => {
                    let texture = crate::texture::load(
                        ctx,
                        "my-avatar-preview",
                        loaded.preview.clone(),
                        egui::TextureOptions::LINEAR,
                    );
                    self.picture = Some((loaded, texture));
                    (self.zoom, self.cx, self.cy) = (1.0, 0.5, 0.5);
                    self.error = None;
                }
                Err(LoadError::Problem(p)) => self.error = Some(problem_text(p).to_owned()),
                Err(LoadError::Unreadable) => {
                    self.error = Some(t("myprofile.avatar_failed").to_owned());
                }
            }
        }
        if self.pick.is_some() || self.load.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn body(&mut self, ui: &mut Ui, _ctx: &Context, saving: bool) -> AvatarOut {
        let p = theme::palette(ui);
        let mut out = AvatarOut::default();
        let busy_picking = self.pick.is_some() || self.load.is_some();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).color(p.error));
                }
                if let Some((loaded, texture)) = &self.picture {
                    let (w, h) = (loaded.width, loaded.height);
                    ui.vertical_centered(|ui| {
                        let (rect, response) = ui.allocate_exact_size(
                            vec2(CROP_SIDE, CROP_SIDE),
                            Sense::click_and_drag(),
                        );
                        let crop = Crop::zoomed(w, h, self.zoom, self.cx, self.cy);
                        if let Some(texture) = texture {
                            paint_crop(ui, rect, texture, crop, (w, h));
                        }
                        if response.dragged() {
                            let d = response.drag_delta();
                            let per_px = crop.side as f32 / CROP_SIDE;
                            self.cx = (self.cx - d.x * per_px / w as f32).clamp(0.0, 1.0);
                            self.cy = (self.cy - d.y * per_px / h as f32).clamp(0.0, 1.0);
                        }
                        if response.hovered() {
                            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                            self.zoom = (self.zoom + scroll * 0.004).clamp(1.0, MAX_ZOOM);
                        }
                    });
                    ui.horizontal(|ui| {
                        label(ui, t("myprofile.zoom"));
                        ui.add(egui::Slider::new(&mut self.zoom, 1.0..=MAX_ZOOM).show_value(false));
                    });
                }
                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((loaded, _)) = &self.picture {
                        let button = egui::Button::new(
                            RichText::new(t("myprofile.update")).color(p.on_primary),
                        )
                        .fill(p.primary);
                        if ui.add_enabled(!saving, button).clicked() {
                            let crop = Crop::zoomed(
                                loaded.width,
                                loaded.height,
                                self.zoom,
                                self.cx,
                                self.cy,
                            );
                            out.send = Some((loaded.bytes.clone(), crop));
                        }
                    }
                    if ui.button(t("myprofile.cancel")).clicked() {
                        out.cancel = true;
                    }
                    if ui
                        .add_enabled(
                            !busy_picking && !saving,
                            egui::Button::new(t("myprofile.choose_photo")),
                        )
                        .clicked()
                    {
                        out.choose = true;
                    }
                    if saving || busy_picking {
                        ui.add(egui::Spinner::new());
                    }
                });
            });
        out
    }
}

/// Draws the part of the picture `crop` selects into `rect`, with the round outline the avatar
/// will have.
fn paint_crop(ui: &Ui, rect: Rect, texture: &TextureHandle, crop: Crop, size: (u32, u32)) {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let uv = Rect::from_min_max(
        Pos2::new(crop.x as f32 / w, crop.y as f32 / h),
        Pos2::new(
            (crop.x + crop.side) as f32 / w,
            (crop.y + crop.side) as f32 / h,
        ),
    );
    let painter = ui.painter_at(rect);
    painter.image(texture.id(), rect, uv, Color32::WHITE);
    painter.circle_stroke(
        rect.center(),
        CROP_SIDE / 2.0 - 1.0,
        Stroke::new(2.0, Color32::WHITE),
    );
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::palette(ui).divider),
        egui::StrokeKind::Inside,
    );
}

// ---- the online / busy switch ----------------------------------------------------------------

/// The "Status" row of the account dialog: online or busy (the PC client's menu offers these
/// two). Returns the mode the user clicked.
pub fn mode_picker(ui: &mut Ui, state: &State) -> Option<UserMode> {
    let p = theme::palette(ui);
    let current = state.user_mode().verified();
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(100.0, 18.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(100.0);
                ui.label(RichText::new(t("myprofile.mode")).color(p.text_secondary));
            },
        );
        for (mode, key, colour) in [
            (
                UserMode::Available,
                "myprofile.mode_online",
                Color32::from_rgb(0x2b, 0xb6, 0x73),
            ),
            (UserMode::Busy, "myprofile.mode_busy", p.error),
        ] {
            let text = RichText::new(format!("\u{2022} {}", t(key)));
            let text = if current == mode {
                text.color(colour)
            } else {
                text
            };
            if ui.selectable_label(current == mode, text).clicked() {
                picked = Some(mode);
            }
        }
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, MyProfile, MyProfileEvent, UserId};

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("1"),
            display_name: "Lan".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::MyProfile(MyProfileEvent::Loaded(MyProfile {
            gender: Some(Gender::Female),
            birthday: Some(zalor_model::Birthday {
                day: 3,
                month: 2,
                year: Some(1999),
            }),
            ..MyProfile::default()
        })));
        s
    }

    #[test]
    fn the_dialog_starts_from_the_profile_and_is_not_dirty() {
        let d = EditDialog::new(&state());
        assert_eq!(d.name, "Lan");
        assert_eq!((d.day, d.month, d.year), (3, 2, 1999));
        assert!(!d.dirty());
        assert!(!d.can_save());
    }

    #[test]
    fn saving_needs_a_change_and_a_name() {
        let mut d = EditDialog::new(&state());
        d.name = "Lan Anh".into();
        assert!(d.can_save());
        d.name = " \u{1}".into();
        assert!(d.dirty());
        assert!(!d.can_save(), "an empty name cannot be saved");
        d.name = "Lan".into();
        d.gender = Some(Gender::Male);
        assert!(d.can_save());
    }

    #[test]
    fn submit_checks_then_asks_the_client() {
        let mut s = state();
        let mut d = EditDialog::new(&s);
        d.name = "Lan Anh".into();
        d.year = 2020;
        assert!(d.submit(&mut s).is_none());
        assert_eq!(d.problem, Some(EditProblem::BirthdayInvalid));
        assert!(d.birthday_error().is_some());
        d.year = 1999;
        let command = d.submit(&mut s).expect("valid");
        assert!(matches!(
            command,
            zalor_model::Command::MyProfile(zalor_model::MyProfileCommand::Update(ref e))
                if e.name == "Lan Anh" && e.dob_wire().as_deref() == Some("1999-02-03")
        ));
        assert!(d.sent);
        assert!(s.my_profile().saving());
    }

    #[test]
    fn a_missing_name_is_reported_inline() {
        let mut s = state();
        let mut d = EditDialog::new(&s);
        d.name = String::new();
        assert!(d.submit(&mut s).is_none());
        assert_eq!(d.name_error(), Some(t("myprofile.err_name_required")));
    }

    #[test]
    fn server_refusals_are_worded_per_field() {
        let mut d = EditDialog::new(&state());
        d.failure = Some(EditFailure::Name);
        assert_eq!(d.name_error(), Some(t("myprofile.err_name")));
        assert_eq!(d.general_error(), None);
        d.failure = Some(EditFailure::Birthday);
        assert!(d.birthday_error().is_some());
        d.failure = Some(EditFailure::Network);
        assert_eq!(d.general_error(), Some(t("myprofile.err_network")));
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        // Noise so the file is not tiny.
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x * 7 + y * 13) as u8, (x ^ y) as u8, (x * y) as u8])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn pictures_are_checked_before_they_are_shown() {
        let ok = inspect(png(300, 260)).unwrap();
        assert_eq!((ok.width, ok.height), (300, 260));
        assert!(ok.preview.size[0] <= PREVIEW_SIDE as usize);
        assert_eq!(
            inspect(vec![0; 100]).err(),
            Some(LoadError::Problem(AvatarProblem::TooSmallFile))
        );
        assert_eq!(
            inspect(png(200, 400)).err(),
            Some(LoadError::Problem(AvatarProblem::TooSmallPicture))
        );
        assert_eq!(inspect(vec![7; 20_000]).err(), Some(LoadError::Unreadable));
    }

    #[test]
    fn requests_are_queued_on_the_context() {
        let ctx = Context::default();
        request(&ctx, Request::EditProfile);
        request(&ctx, Request::ChangeAvatar);
        assert_eq!(
            take_requests(&ctx),
            vec![Request::EditProfile, Request::ChangeAvatar]
        );
        assert!(take_requests(&ctx).is_empty());
    }
}
