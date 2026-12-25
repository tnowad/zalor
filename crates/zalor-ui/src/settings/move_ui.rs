//! Settings, Sync & backup, "Move to another device": choose what goes, show or read the code,
//! compare the number, watch it go. The work is the app's ([`crate::move_api`]).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use egui::{RichText, TextureHandle, TextureOptions, Ui, Vec2};
use zalor_model::State;

use crate::app_prefs::AppPrefs;
use crate::attach::pick::PickKind;
use crate::attach::scan::{CameraFeed, still_camera};
use crate::backup_ui::Password;
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::section::card;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{note, radio};
use crate::i18n::{t, tf};
use crate::move_api::{Failure, Mover, Parts, SendOptions, Session, Stage, What, mover};
use crate::move_prefs::Portable;
use crate::platform::ExportTo;
use crate::theme;
use crate::tokens::{space, text};

/// The side of the code and of the camera's picture.
const PICTURE: f32 = 260.0;
/// A cautious figure for a home network, for the time said before the start.
const BYTES_PER_SECOND: u64 = 4 * 1024 * 1024;
/// How soon a dialog's answer is looked for again.
const LOOK_AGAIN: Duration = Duration::from_millis(200);
/// How often a camera picture is searched.
const LOOK_EVERY: f64 = 0.25;

/// Where the card is. Dropping it closes the camera and the connection.
#[derive(Default)]
pub(crate) enum Page {
    #[default]
    Closed,
    Choose(Box<Choose>),
    Enter(Box<Enter>),
    Open(Box<Open>),
    Moving(Box<Moving>),
}

/// What to send, and how.
#[derive(Default)]
pub(crate) struct Choose {
    what: What,
    hidden: bool,
    pin: String,
    /// Into a file, for devices without a common network.
    to_file: bool,
    password: String,
    again: String,
    /// The save dialog under way.
    picking: Option<Receiver<Option<PathBuf>>>,
}

/// A backup file to read.
#[derive(Default)]
pub(crate) struct Open {
    picking: Option<Receiver<Vec<PathBuf>>>,
    path: Option<PathBuf>,
    password: String,
}

/// By way of a file.
enum File {
    /// With the file a phone wrote, until the user has been asked where it goes.
    Save(Option<PathBuf>),
    Open,
}

#[derive(Default)]
pub(crate) struct Enter {
    code: String,
    camera: Option<Camera>,
    error: Option<String>,
}

struct Camera {
    feed: Box<dyn CameraFeed>,
    picture: Option<TextureHandle>,
    looking: Option<Receiver<Vec<String>>>,
    looked: f64,
}

pub(crate) struct Moving {
    session: Box<dyn Session>,
    sending: bool,
    /// The code as a texture.
    qr: Option<TextureHandle>,
    /// Take the other device's settings, once asked.
    settings: bool,
    applied: bool,
    /// The other device's settings and lists, until the merge is done.
    theirs: Option<Box<Portable>>,
    file: Option<File>,
}

impl Moving {
    fn new(session: Box<dyn Session>, sending: bool) -> Self {
        Self {
            session,
            sending,
            qr: None,
            settings: false,
            applied: false,
            theirs: None,
            file: None,
        }
    }
}

/// A choice the button below then applies.
fn option(ui: &mut Ui, on: &mut bool, label: &str, hint: &str, enabled: bool) {
    let id = ui.scope_id().with(label);
    if Checkbox::new(id, *on, label)
        .enabled(enabled)
        .show_row(ui, Some(hint))
        .clicked()
    {
        *on = !*on;
    }
}

fn size_line(bytes: u64, cut: bool, ui: &mut Ui) {
    let size = zalor_model::storage::format_bytes(bytes);
    let minutes = bytes / BYTES_PER_SECOND / 60;
    let line = if minutes == 0 {
        tf("move.size_quick", &[("size", &size)])
    } else {
        let minutes = (minutes + 1).to_string();
        tf("move.size_minutes", &[("size", &size), ("n", &minutes)])
    };
    ui.label(line);
    if cut {
        note::muted(ui, t("move.cut"));
    }
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn failure_text(failure: Failure) -> &'static str {
    match failure {
        Failure::NotSignedIn => t("err.not_signed_in"),
        Failure::NoNetwork => t("move.err_network"),
        Failure::BadCode => t("move.err_code"),
        Failure::Unreachable => t("move.err_unreachable"),
        Failure::Expired => t("move.err_expired"),
        Failure::Refused => t("move.err_refused"),
        Failure::OtherAccount => t("move.err_account"),
        Failure::Busy => t("move.err_busy"),
        Failure::Version => t("move.err_version"),
        Failure::Cancelled => t("move.err_cancelled"),
        Failure::Locked => t("move.err_locked"),
        Failure::Damaged => t("move.err_damaged"),
        Failure::Disk => t("move.err_disk"),
        Failure::HiddenUnknown => t("move.err_hidden"),
        Failure::WrongPassword => t("move.err_password"),
        Failure::NotBackup => t("move.err_backup"),
        Failure::Partly(_) => t("move.err_partly"),
    }
}

/// The card, when the app can move.
pub(crate) fn show(ui: &mut Ui, page: &mut Page, state: &State, prefs: &mut AppPrefs) {
    if let Some(app) = mover() {
        draw(ui, app.as_ref(), page, state, prefs);
    }
}

fn draw(ui: &mut Ui, app: &dyn Mover, page: &mut Page, state: &State, prefs: &mut AppPrefs) {
    card(ui, t("move.title"), |ui| {
        let next = match page {
            Page::Closed => closed(ui),
            Page::Choose(form) => choose(ui, app, state, prefs, form),
            Page::Enter(enter) => enter_code(ui, app, enter),
            Page::Open(open) => open_file(ui, app, open),
            Page::Moving(moving) => moving_body(ui, moving, prefs),
        };
        if let Some(next) = next {
            *page = next;
            ui.ctx().request_repaint();
        }
    });
}

fn closed(ui: &mut Ui) -> Option<Page> {
    note::muted(ui, t("move.hint"));
    let mut next = None;
    let choose = |to_file| {
        Page::Choose(Box::new(Choose {
            what: if to_file { What::NoFiles } else { What::All },
            to_file,
            ..Choose::default()
        }))
    };
    ui.horizontal_wrapped(|ui| {
        if Button::primary(t("move.send")).show(ui).clicked() {
            next = Some(choose(false));
        }
        if Button::secondary(t("move.receive")).show(ui).clicked() {
            next = Some(Page::Enter(Box::default()));
        }
    });
    ui.add_space(space::XS);
    note::muted(ui, t("move.file"));
    ui.horizontal_wrapped(|ui| {
        if Button::secondary(t("move.save_file")).show(ui).clicked() {
            next = Some(choose(true));
        }
        if Button::secondary(t("move.open_file")).show(ui).clicked() {
            next = Some(Page::Open(Box::default()));
        }
    });
    next
}

fn cancel(ui: &mut Ui) -> bool {
    Button::secondary(t("common.cancel")).show(ui).clicked()
}

fn choose(
    ui: &mut Ui,
    app: &dyn Mover,
    state: &State,
    prefs: &AppPrefs,
    form: &mut Choose,
) -> Option<Page> {
    let mut options = vec![
        (What::All, t("move.what_all")),
        (What::NoFiles, t("move.what_no_files")),
        (What::Settings, t("move.what_settings")),
    ];
    if form.to_file {
        // Downloaded files are not in a backup.
        options.remove(0);
    }
    radio::show(ui, "move-what", &options, &mut form.what);
    // Only with a hidden chats' PIN set can it be told that the user opens them.
    let has_pin = matches!(state.hidden_pin(), zalor_model::HiddenPin::Set(_));
    if has_pin && form.what != What::Settings {
        option(
            ui,
            &mut form.hidden,
            t("move.hidden"),
            t("move.hidden_hint"),
            true,
        );
        if form.hidden {
            field(ui, "zalor-move-pin", &mut form.pin, t("move.pin"));
        }
    }
    if form.to_file {
        field(
            ui,
            "zalor-move-password",
            &mut form.password,
            t("backup.password"),
        );
        if !form.password.is_empty() {
            field(
                ui,
                "zalor-move-again",
                &mut form.again,
                t("backup.password_again"),
            );
        }
        if form.password.is_empty() {
            note::error(ui, t("move.password_none"));
        } else {
            note::muted(ui, t("backup.password_warning"));
        }
    }
    let opened = form.hidden && state.is_hidden_pin(&form.pin);
    note::muted(ui, t("move.stays"));
    if !form.to_file {
        note::muted(ui, t("move.restart"));
    }
    let mut next = None;
    if let Some(picking) = &form.picking {
        match picking.try_recv() {
            Ok(Some(path)) => next = Some(save(app, form, opened, prefs, path, false)),
            Ok(None) | Err(TryRecvError::Disconnected) => form.picking = None,
            Err(TryRecvError::Empty) => ui.ctx().request_repaint_after(LOOK_AGAIN),
        }
    }
    ui.horizontal_wrapped(|ui| {
        let ready = (!form.hidden || opened || form.what == What::Settings)
            && (!form.to_file || form.password.is_empty() || form.password == form.again)
            && form.picking.is_none();
        let label = if form.to_file {
            t("move.save")
        } else {
            t("move.show_code")
        };
        if Button::primary(label).enabled(ready).show(ui).clicked() {
            if !form.to_file {
                let options = send_options(form.what, opened, prefs);
                next = Some(Page::Moving(Box::new(Moving::new(app.send(options), true))));
            } else if let Some(path) = app.scratch_file(&file_name())
                && crate::platform::get().is_some()
            {
                // A phone writes it first and then asks where it goes.
                next = Some(save(app, form, opened, prefs, path, true));
            } else {
                form.picking = Some(save_dialog(ui.ctx()));
            }
        }
        if cancel(ui) {
            next = Some(Page::Closed);
        }
    });
    next
}

fn field(ui: &mut Ui, id: &str, value: &mut String, hint: &str) {
    TextField::new(id, value)
        .password()
        .hint(hint)
        .style(FieldStyle::Filled)
        .width(PICTURE)
        .show(ui);
}

fn send_options(what: What, hidden_chats: bool, prefs: &AppPrefs) -> SendOptions {
    SendOptions {
        what,
        hidden_chats,
        prefs: Portable::of(prefs).to_bytes(),
    }
}

fn save(
    app: &dyn Mover,
    form: &mut Choose,
    hidden: bool,
    prefs: &AppPrefs,
    path: PathBuf,
    phone: bool,
) -> Page {
    let password = Password(std::mem::take(&mut form.password));
    let options = send_options(form.what, hidden, prefs);
    let session = app.save_file(path.clone(), password, options);
    let mut moving = Moving::new(session, true);
    moving.file = Some(File::Save(phone.then_some(path)));
    Page::Moving(Box::new(moving))
}

fn file_name() -> String {
    format!(
        "zalor-{}.{}",
        chrono::Local::now().format("%Y%m%d"),
        crate::settings_ui::ARCHIVE_EXTENSION
    )
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn save_dialog(ctx: &egui::Context) -> Receiver<Option<PathBuf>> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("zalor-move-save".into())
        .spawn(move || {
            let dialog = rfd::FileDialog::new()
                .set_title(t("move.save_file"))
                .set_file_name(file_name());
            let _ = tx.send(dialog.save_file());
            ctx.request_repaint();
        });
    if let Err(e) = spawned {
        log::warn!("cannot open the file dialog: {e}");
    }
    rx
}

/// No dialog here: a phone writes first and shares after, the web has no move.
#[cfg(any(target_arch = "wasm32", target_os = "android"))]
fn save_dialog(_ctx: &egui::Context) -> Receiver<Option<PathBuf>> {
    channel().1
}

fn open_file(ui: &mut Ui, app: &dyn Mover, open: &mut Open) -> Option<Page> {
    note::muted(ui, t("move.open_hint"));
    if let Some(picking) = &open.picking {
        match picking.try_recv() {
            Ok(paths) => {
                open.path = paths.into_iter().next().or(open.path.take());
                open.picking = None;
            }
            Err(TryRecvError::Disconnected) => open.picking = None,
            Err(TryRecvError::Empty) => ui.ctx().request_repaint_after(LOOK_AGAIN),
        }
    }
    if let Some(name) = open.path.as_ref().and_then(|p| p.file_name()) {
        ui.label(name.to_string_lossy());
        field(
            ui,
            "zalor-move-open-password",
            &mut open.password,
            t("backup.password_if_any"),
        );
    }
    let mut next = None;
    ui.horizontal_wrapped(|ui| {
        if let Some(path) = &open.path
            && Button::primary(t("move.open")).show(ui).clicked()
        {
            let password = Password(std::mem::take(&mut open.password));
            let mut moving = Moving::new(app.open_file(path.clone(), password), false);
            moving.file = Some(File::Open);
            next = Some(Page::Moving(Box::new(moving)));
        }
        if Button::secondary(t("backup.choose_file"))
            .enabled(open.picking.is_none())
            .show(ui)
            .clicked()
        {
            open.picking = Some(crate::attach::pick::spawn_dialog(PickKind::Files));
        }
        if cancel(ui) {
            next = Some(Page::Closed);
        }
    });
    next
}

fn connect(app: &dyn Mover, code: &str) -> Page {
    Page::Moving(Box::new(Moving::new(app.receive(code), false)))
}

fn enter_code(ui: &mut Ui, app: &dyn Mover, enter: &mut Enter) -> Option<Page> {
    note::muted(ui, t("move.enter_hint"));
    TextField::new("zalor-move-code", &mut enter.code)
        .hint(t("move.code"))
        .style(FieldStyle::Filled)
        .char_limit(64)
        .show(ui);
    let metered = app.metered();
    if metered {
        note::error(ui, t("move.metered"));
    }
    let mut next = None;
    if let Some(found) = camera_step(ui, enter) {
        enter.code = found;
        enter.camera = None;
        // On a network that may cost money the button is pressed by the user.
        if !metered {
            next = Some(connect(app, &enter.code));
        }
    }
    if let Some(error) = &enter.error {
        note::error(ui, error.clone());
    }
    ui.horizontal_wrapped(|ui| {
        let label = if metered {
            t("move.connect_anyway")
        } else {
            t("move.connect")
        };
        if Button::primary(label)
            .enabled(!enter.code.trim().is_empty())
            .show(ui)
            .clicked()
        {
            next = Some(connect(app, &enter.code));
        }
        if enter.camera.is_none()
            && let Some(camera) = still_camera()
            && Button::secondary(t("move.scan")).show(ui).clicked()
        {
            match camera.open() {
                Ok(feed) => {
                    enter.error = None;
                    enter.camera = Some(Camera {
                        feed,
                        picture: None,
                        looking: None,
                        looked: 0.0,
                    });
                }
                Err(e) => enter.error = Some(tf("scan.err_camera", &[("e", e.as_str())])),
            }
        }
        if cancel(ui) {
            next = Some(Page::Closed);
        }
    });
    next
}

/// Shows the camera's picture and returns the move's code once one is in it.
fn camera_step(ui: &mut Ui, enter: &mut Enter) -> Option<String> {
    let camera = enter.camera.as_mut()?;
    let now = ui.input(|i| i.time);
    if let Some(rx) = &camera.looking
        && let Ok(codes) = rx.try_recv()
    {
        camera.looking = None;
        if let Some(code) = codes.into_iter().find(|c| c.starts_with("ZALORMOVE:")) {
            return Some(code);
        }
    }
    match camera.feed.frame() {
        Some(Ok(image)) => {
            let size = [image.width() as usize, image.height() as usize];
            camera.picture = crate::texture::load(
                ui.ctx(),
                "zalor-move-camera",
                egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                TextureOptions::LINEAR,
            );
            if camera.looking.is_none() && now - camera.looked >= LOOK_EVERY {
                camera.looked = now;
                let (tx, rx) = channel();
                let ctx = ui.ctx().clone();
                let spawned = std::thread::Builder::new()
                    .name("zalor-move-scan".into())
                    .spawn(move || {
                        let found = crate::qr_scan::decode(&image.into());
                        let _ = tx.send(found);
                        ctx.request_repaint();
                    });
                camera.looking = spawned.is_ok().then_some(rx);
            }
        }
        Some(Err(e)) => {
            enter.error = Some(tf("scan.err_camera", &[("e", e.as_str())]));
            enter.camera = None;
            return None;
        }
        None => {}
    }
    if let Some(picture) = &camera.picture {
        let side = PICTURE.min(ui.available_width());
        ui.add(egui::Image::new(picture).max_size(Vec2::splat(side)));
    }
    ui.ctx().request_repaint_after(Duration::from_millis(50));
    None
}

fn number_line(ui: &mut Ui, number: &str) {
    let spaced = format!(
        "{} {}",
        number.get(..3).unwrap_or(number),
        number.get(3..).unwrap_or_default()
    );
    ui.label(
        RichText::new(spaced)
            .font(theme::semibold(text::HEADLINE))
            .color(theme::palette(ui).text),
    );
}

fn progress(ui: &mut Ui, done: u64, total: u64) {
    #[expect(clippy::cast_precision_loss, reason = "a bar")]
    let fraction = done as f32 / total.max(1) as f32;
    ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).show_percentage());
    let done = zalor_model::storage::format_bytes(done);
    let total = zalor_model::storage::format_bytes(total);
    note::muted(ui, tf("move.of", &[("done", &done), ("total", &total)]));
}

fn failed(ui: &mut Ui, failure: Failure) {
    note::error(ui, failure_text(failure));
    if let Failure::Partly(added) = failure {
        listed(ui, added);
    }
}

/// What a move that stopped while adding left on this device.
fn listed(ui: &mut Ui, added: Parts) {
    names(ui, added);
    note::muted(ui, t("move.added_again"));
}

fn names(ui: &mut Ui, parts: Parts) {
    let all = [
        (parts.history, "move.added_history"),
        (parts.imported, "move.added_imported"),
        (parts.drafts, "move.added_drafts"),
        (parts.stickers, "move.added_stickers"),
    ];
    for (_, key) in all.into_iter().filter(|(there, _)| *there) {
        ui.label(t(key));
    }
    if parts.files > 0 {
        let n = parts.files.to_string();
        ui.label(tf("move.added_files", &[("n", &n)]));
    }
}

/// The code to read or type on the other device.
fn waiting(ui: &mut Ui, moving: &mut Moving, code: &str, qr: &zalor_model::QrImage) {
    note::muted(ui, t("move.scan_this"));
    if moving.qr.is_none()
        && let Ok(image) = crate::qr::to_color_image(qr)
    {
        moving.qr = crate::texture::load(ui.ctx(), "zalor-move-qr", image, TextureOptions::NEAREST);
    }
    if let Some(picture) = &moving.qr {
        let side = PICTURE.min(ui.available_width());
        ui.add(egui::Image::new(picture).fit_to_exact_size(Vec2::splat(side)));
    }
    note::muted(ui, t("move.or_type"));
    // Two lines of three groups: all of it in view on the narrowest window.
    let groups: Vec<&str> = code.split('-').collect();
    for half in groups.chunks(3) {
        ui.label(RichText::new(half.join("-")).font(egui::FontId::monospace(text::HEADLINE)));
    }
}

fn done(ui: &mut Ui, moving: &mut Moving, cut: bool, prefs: &mut AppPrefs) {
    if let Some(theirs) = moving.theirs.take() {
        theirs.merge_lists(prefs);
        if moving.settings {
            theirs.use_settings(prefs);
        }
    }
    let said = match &mut moving.file {
        Some(File::Save(written)) => {
            // Once: the system's own dialog asks where the copy goes.
            if let Some(path) = written.take()
                && let Some(platform) = crate::platform::get()
            {
                platform.export(&path, ExportTo::Chosen);
            }
            t("move.saved")
        }
        None if moving.sending => t("move.done_sending"),
        _ => t("move.done"),
    };
    ui.label(said);
    if cut {
        note::muted(ui, t("move.cut"));
    }
    note::muted(ui, t("move.stays"));
}

fn lost(ui: &mut Ui, moving: &Moving, done: u64, total: u64) {
    ui.label(if moving.sending {
        t("move.lost_sending")
    } else {
        t("move.lost")
    });
    progress(ui, done, total);
    if moving.sending {
        note::muted(ui, t("move.lost_hint"));
        if Button::secondary(t("move.new_code")).show(ui).clicked() {
            moving.session.renew();
        }
    }
}

fn moving_body(ui: &mut Ui, moving: &mut Moving, prefs: &mut AppPrefs) -> Option<Page> {
    let stage = moving.session.stage();
    let unread = moving.session.unread();
    // The work runs on its own thread and the countdowns run by themselves.
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    let mut close = false;
    // What the button that ends it says.
    let mut end = t("common.cancel");
    match stage {
        Stage::Preparing => {
            let label = match moving.file {
                Some(File::Open) => t("move.reading"),
                _ => t("move.preparing"),
            };
            crate::components::loading::show(ui, Some(label));
        }
        Stage::Waiting {
            code,
            qr,
            seconds_left,
            bytes,
            cut,
        } => {
            waiting(ui, moving, &code, &qr);
            size_line(bytes, cut, ui);
            note::muted(ui, tf("move.valid", &[("time", &clock(seconds_left))]));
        }
        Stage::Confirm {
            number,
            bytes,
            seconds_left,
            cut,
        } => {
            ui.label(t("move.confirm"));
            number_line(ui, &number);
            size_line(bytes, cut, ui);
            note::muted(ui, tf("move.valid", &[("time", &clock(seconds_left))]));
            ui.horizontal_wrapped(|ui| {
                if Button::primary(t("move.same")).show(ui).clicked() {
                    moving.session.confirm(true);
                }
                if Button::danger(t("move.different")).show(ui).clicked() {
                    moving.session.confirm(false);
                }
            });
        }
        Stage::Connecting => crate::components::loading::show(ui, Some(t("move.connecting"))),
        Stage::Compare { number } => {
            ui.label(t("move.compare"));
            number_line(ui, &number);
        }
        Stage::Running {
            done,
            total,
            seconds_left,
        } => {
            progress(ui, done, total);
            if let Some(left) = seconds_left {
                note::muted(ui, tf("move.left", &[("time", &clock(left))]));
            }
            if !moving.sending && Button::secondary(t("move.pause")).show(ui).clicked() {
                moving.session.pause(true);
            }
        }
        Stage::Paused { done, total } => {
            ui.label(t("move.paused"));
            progress(ui, done, total);
            if Button::primary(t("move.resume")).show(ui).clicked() {
                moving.session.pause(false);
            }
        }
        Stage::Lost { done, total } => lost(ui, moving, done, total),
        Stage::Received { prefs: theirs } => received(ui, moving, &theirs, prefs),
        Stage::Applying => crate::components::loading::show(ui, Some(t("move.applying"))),
        Stage::Done { cut } => {
            done(ui, moving, cut, prefs);
            end = t("common.close");
        }
        Stage::Failed(failure) => {
            failed(ui, failure);
            end = t("common.close");
        }
    }
    if unread != Parts::default() {
        note::error(ui, t("move.unread"));
        names(ui, unread);
    }
    ui.horizontal_wrapped(|ui| {
        close = Button::secondary(end).show(ui).clicked();
    });
    close.then_some(Page::Closed)
}

/// Everything has arrived: ask before this device's settings give way, then merge.
fn received(ui: &mut Ui, moving: &mut Moving, theirs: &Arc<Vec<u8>>, prefs: &mut AppPrefs) {
    ui.label(match moving.file {
        Some(File::Open) => t("move.file_read"),
        _ => t("move.received"),
    });
    let theirs = Portable::from_bytes(theirs);
    if theirs.as_ref().is_some_and(|p| p.differs(prefs)) {
        option(
            ui,
            &mut moving.settings,
            t("move.use_settings"),
            t("move.use_settings_hint"),
            !moving.applied,
        );
    }
    if Button::primary(t("move.add"))
        .enabled(!moving.applied)
        .show(ui)
        .clicked()
    {
        // Taken once everything else was added.
        moving.theirs = theirs.map(Box::new);
        moving.applied = true;
        moving.session.apply();
    }
    ui.add_space(space::XS);
}

#[cfg(test)]
#[path = "move_ui_tests.rs"]
mod tests;
