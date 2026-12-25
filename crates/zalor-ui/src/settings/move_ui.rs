//! Settings, Sync & backup, "Move to another device": choose what goes, show or read the code,
//! compare the number, watch it go. The work is the app's ([`crate::move_api`]).

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use egui::{RichText, TextureHandle, TextureOptions, Ui, Vec2};
use zalor_model::State;

use crate::app_prefs::AppPrefs;
use crate::attach::scan::{CameraFeed, still_camera};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::section::card;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{note, radio};
use crate::i18n::{t, tf};
use crate::move_api::{Added, Failure, Mover, SendOptions, Session, Stage, What, mover};
use crate::move_prefs::Portable;
use crate::theme;
use crate::tokens::{space, text};

/// The side of the code and of the camera's picture.
const PICTURE: f32 = 260.0;
/// A cautious figure for a home network, for the time said before the start.
const BYTES_PER_SECOND: u64 = 4 * 1024 * 1024;
/// How often a camera picture is searched.
const LOOK_EVERY: f64 = 0.25;

/// Where the card is. Dropping it closes the camera and the connection.
#[derive(Default)]
pub(crate) enum Page {
    #[default]
    Closed,
    Choose {
        what: What,
        hidden: bool,
        pin: String,
    },
    Enter(Box<Enter>),
    Moving(Box<Moving>),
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
            Page::Choose { what, hidden, pin } => choose(ui, app, state, prefs, what, hidden, pin),
            Page::Enter(enter) => enter_code(ui, app, enter),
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
    ui.horizontal_wrapped(|ui| {
        if Button::primary(t("move.send")).show(ui).clicked() {
            next = Some(Page::Choose {
                what: What::All,
                hidden: false,
                pin: String::new(),
            });
        }
        if Button::secondary(t("move.receive")).show(ui).clicked() {
            next = Some(Page::Enter(Box::default()));
        }
    });
    note::muted(
        ui,
        if cfg!(target_os = "android") {
            t("move.file_android")
        } else {
            t("move.file")
        },
    );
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
    what: &mut What,
    hidden: &mut bool,
    pin: &mut String,
) -> Option<Page> {
    let options = [
        (What::All, t("move.what_all")),
        (What::NoFiles, t("move.what_no_files")),
        (What::Settings, t("move.what_settings")),
    ];
    radio::show(ui, "move-what", &options, what);
    // Only with a hidden chats' PIN set can it be told that the user opens them.
    let has_pin = matches!(state.hidden_pin(), zalor_model::HiddenPin::Set(_));
    if has_pin && *what != What::Settings {
        option(ui, hidden, t("move.hidden"), t("move.hidden_hint"), true);
        if *hidden {
            TextField::new("zalor-move-pin", pin)
                .password()
                .hint(t("move.pin"))
                .style(FieldStyle::Filled)
                .width(PICTURE)
                .show(ui);
        }
    }
    let opened = *hidden && state.is_hidden_pin(pin);
    note::muted(ui, t("move.stays"));
    let mut next = None;
    ui.horizontal_wrapped(|ui| {
        let ready = !*hidden || opened || *what == What::Settings;
        if Button::primary(t("move.show_code"))
            .enabled(ready)
            .show(ui)
            .clicked()
        {
            let options = SendOptions {
                what: *what,
                hidden_chats: opened,
                prefs: Portable::of(prefs).to_bytes(),
            };
            next = Some(Page::Moving(Box::new(Moving::new(app.send(options), true))));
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
        partly(ui, added);
    }
}

/// What a move that stopped while adding left on this device.
fn partly(ui: &mut Ui, added: Added) {
    let parts = [
        (added.history, "move.added_history"),
        (added.imported, "move.added_imported"),
        (added.stickers, "move.added_stickers"),
    ];
    for (_, key) in parts.into_iter().filter(|(there, _)| *there) {
        ui.label(t(key));
    }
    if added.files > 0 {
        let n = added.files.to_string();
        ui.label(tf("move.added_files", &[("n", &n)]));
    }
    note::muted(ui, t("move.added_again"));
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

fn moving_body(ui: &mut Ui, moving: &mut Moving, prefs: &mut AppPrefs) -> Option<Page> {
    let stage = moving.session.stage();
    // The work runs on its own thread and the countdowns run by themselves.
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    let mut close = false;
    // What the button that ends it says.
    let mut end = t("common.cancel");
    match stage {
        Stage::Preparing => crate::components::loading::show(ui, Some(t("move.preparing"))),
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
        Stage::Lost { done, total } => {
            ui.label(if moving.sending {
                t("move.lost_sending")
            } else {
                t("move.lost")
            });
            progress(ui, done, total);
        }
        Stage::Received { prefs: theirs } => received(ui, moving, &theirs, prefs),
        Stage::Applying => crate::components::loading::show(ui, Some(t("move.applying"))),
        Stage::Done { cut } => {
            if let Some(theirs) = moving.theirs.take() {
                theirs.merge_lists(prefs);
                if moving.settings {
                    theirs.use_settings(prefs);
                }
            }
            ui.label(if moving.sending {
                t("move.done_sending")
            } else {
                t("move.done")
            });
            if cut {
                note::muted(ui, t("move.cut"));
            }
            note::muted(ui, t("move.stays"));
            end = t("common.close");
        }
        Stage::Failed(failure) => {
            failed(ui, failure);
            end = t("common.close");
        }
    }
    ui.horizontal_wrapped(|ui| {
        close = Button::secondary(end).show(ui).clicked();
    });
    close.then_some(Page::Closed)
}

/// Everything has arrived: ask before this device's settings give way, then merge.
fn received(ui: &mut Ui, moving: &mut Moving, theirs: &Arc<Vec<u8>>, prefs: &mut AppPrefs) {
    ui.label(t("move.received"));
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
