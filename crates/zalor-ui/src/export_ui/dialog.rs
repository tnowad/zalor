//! The export dialog: what to export, then the download of what is missing, the writing and
//! the result.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{Datelike, NaiveDate};
use egui::{Context, Id, RichText, ScrollArea, Ui};
use zalor_export::{
    Formats, Include, Options, Progress, Summary, Target, Watch, parse_date, safe_name,
    wanted_download,
};
use zalor_model::storage::FilePrefs;
use zalor_model::{ConvId, State, UserId};

use super::data::{AppSource, Loaded};
use super::{LOCAL, LocalData, UiWords};
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::radio::Radio;
use crate::components::scroll::finger_scroll;
use crate::components::text_field::TextField;
use crate::i18n::{language, t, t_dyn, tf};
use crate::model::ModelCore;
use crate::theme;
use crate::tokens::{space, text};

/// Seconds between two downloads, so that fetching what is missing stays gentle.
const DOWNLOAD_GAP: f64 = 1.0;
/// A download that has not ended after this long is given up.
const DOWNLOAD_TIMEOUT: f64 = 600.0;
const LIST_HEIGHT: f32 = 160.0;
const WIDTH: f32 = 440.0;

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of a form"
)]
pub(super) struct Form {
    /// Opened from one chat: no list.
    pub single: Option<ConvId>,
    pub selected: BTreeSet<ConvId>,
    pub search: String,
    pub from: String,
    pub to: String,
    pub formats: Formats,
    pub include: Include,
    pub download: bool,
    pub initials: bool,
    pub zip: bool,
    pub password: String,
    pub pin: String,
    pub unencrypted_ok: bool,
}

/// A day typed as DD/MM/YYYY or YYYY-MM-DD. A year of two digits is not taken for one.
fn day(text: &str) -> Option<NaiveDate> {
    let text = text.trim();
    crate::search_filter_ui::parse_date(text)
        .or_else(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
        .filter(|d| d.year() >= 1000)
}

/// The start of that day here, or of the day after it.
fn instant(text: &str, after: bool) -> Option<i64> {
    let day = day(text)?.format("%Y-%m-%d").to_string();
    parse_date(&day, after, None)
}

impl Form {
    pub(super) fn new(single: Option<ConvId>) -> Self {
        Self {
            selected: single.iter().cloned().collect(),
            single,
            search: String::new(),
            from: String::new(),
            to: String::new(),
            formats: Formats::default(),
            include: Include::default(),
            download: false,
            initials: false,
            // Android hands one file to the system's picker.
            zip: cfg!(target_os = "android"),
            password: String::new(),
            pin: String::new(),
            unencrypted_ok: false,
        }
    }

    fn password(&self) -> Option<String> {
        (self.zip && !self.password.is_empty()).then(|| self.password.clone())
    }

    pub(super) fn needs_pin(&self, state: &State) -> bool {
        self.selected.iter().any(|c| state.is_hidden(c))
    }

    /// Whether a chosen chat is end-to-end encrypted and the file would not be.
    pub(super) fn warns_encrypted(&self, state: &State) -> bool {
        self.password().is_none() && self.selected.iter().any(|c| state.e2ee(c).is_some())
    }

    fn dates_ok(&self) -> bool {
        [&self.from, &self.to]
            .iter()
            .all(|d| d.trim().is_empty() || day(d).is_some())
    }

    /// What the two date fields were read as, so that day and month cannot be mistaken.
    pub(super) fn understood(&self) -> Option<String> {
        if !self.dates_ok() {
            return None;
        }
        let said = |d: &str| day(d).map(|d| d.format("%d/%m/%Y").to_string());
        match (said(&self.from), said(&self.to)) {
            (Some(from), Some(to)) => {
                Some(tf("words.export_between", &[("from", &from), ("to", &to)]))
            }
            (Some(from), None) => Some(tf("words.export_since", &[("from", &from)])),
            (None, Some(to)) => Some(tf("words.export_until", &[("to", &to)])),
            (None, None) => None,
        }
    }

    /// Why the export may not start: the key of the line said next to the button.
    pub(super) fn blocked(&self, state: &State) -> Option<&'static str> {
        let f = self.formats;
        if state.hidden_withheld() {
            Some("export.hidden_unknown")
        } else if self.selected.is_empty() {
            Some("export.need_chat")
        } else if !(f.html || f.text || f.json) {
            Some("export.need_format")
        } else if !self.dates_ok() {
            Some("export.bad_date")
        } else if self.needs_pin(state) && !state.is_hidden_pin(&self.pin) {
            Some("export.need_pin")
        } else if self.warns_encrypted(state) && !self.unencrypted_ok {
            Some("export.need_e2ee_ok")
        } else if state.sharing_read().is_none() {
            Some("export.sharing_checking")
        } else {
            None
        }
    }

    /// What to write for the account of `loaded`.
    pub(super) fn options(&self, loaded: &Loaded) -> Options {
        let mut options = Options::new(
            UserId::new(loaded.uid.as_str()),
            crate::time_fmt::now().millis(),
        );
        options.formats = self.formats;
        options.include = self.include;
        // It is not known which chats block sharing: none may give its pictures away.
        if loaded.media_held {
            options.include.pictures = false;
            options.include.videos = false;
        }
        options.initials = self.initials;
        options.from = instant(&self.from, false);
        options.to = instant(&self.to, true);
        options
    }

    /// `zalor-export-<chat>-<date>`.
    /// The chat's name is left out where the file's name must not tell: initials, a password
    /// and a hidden chat.
    pub(super) fn name(&self, state: &State) -> String {
        let tells = !self.initials && self.password().is_none() && !self.needs_pin(state);
        let chat = match self.selected.iter().next() {
            Some(conv) if self.selected.len() == 1 && tells => state
                .conversation(conv)
                .map_or_else(String::new, |c| format!("-{}", c.name)),
            _ => String::new(),
        };
        let date = chrono::Local::now().format("%Y-%m-%d");
        safe_name(&format!("zalor-export{chat}-{date}")).replace('.', "_")
    }
}

/// What the preparing thread gives back.
struct Prepared {
    loaded: Loaded,
    wanted: VecDeque<(String, String)>,
    /// Message writes the export will make.
    total: u64,
}

pub(super) struct Writing {
    cancel: Arc<AtomicBool>,
    /// Whose sign-in it writes for.
    who: (String, u64),
    progress: Arc<Mutex<Progress>>,
    total: u64,
    pub(super) done: Receiver<Result<Summary, String>>,
}

enum Stage {
    Form,
    /// The system's file dialog is open.
    Choosing(Receiver<Option<PathBuf>>),
    Preparing(Receiver<Prepared>, PathBuf),
    Downloading {
        prepared: Box<Prepared>,
        path: PathBuf,
        count: usize,
        /// The URL being fetched and when it was asked for.
        current: Option<(String, f64)>,
        next_at: f64,
    },
    Writing(Writing, PathBuf),
    Done(String),
}

struct Dialog {
    form: Form,
    stage: Stage,
    /// Where sharing is blocked was asked for, if it was not known.
    asked: bool,
}

/// The export dialog of the window, if one is open.
#[derive(Default)]
pub(crate) struct ExportUi {
    dialog: Option<Dialog>,
    /// The account the dialog belongs to.
    account: Option<String>,
}

/// The folder for the zip the system's picker copies from; emptied before each use.
fn temp_dir() -> Option<PathBuf> {
    LOCAL.get().and_then(|l| (l.temp)())
}

fn clear_temp() {
    if let Some(dir) = temp_dir() {
        drop(std::fs::remove_dir_all(dir));
    }
}

/// A path in `dir` that is not taken: `name`, `name 2`, ...
fn free_path(dir: &std::path::Path, name: &str) -> PathBuf {
    (2..1000)
        .map(|n| dir.join(format!("{name} {n}")))
        .fold(
            dir.join(name),
            |best, next| {
                if best.exists() { next } else { best }
            },
        )
}

#[cfg(not(target_os = "android"))]
fn choose(ctx: &Context, zip: bool, name: String) -> Option<Receiver<Option<PathBuf>>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    let title = t("export.title");
    std::thread::Builder::new()
        .name("zalor-export-dialog".into())
        .spawn(move || {
            let dialog = rfd::FileDialog::new().set_title(title);
            let path = if zip {
                dialog.set_file_name(format!("{name}.zip")).save_file()
            } else {
                dialog.pick_folder().map(|dir| free_path(&dir, &name))
            };
            let _ = tx.send(path);
            ctx.request_repaint();
        })
        .ok()
        .map(|_| rx)
}

/// Android writes into the app's own folder first ([`Platform::export`] copies it out).
///
/// [`Platform::export`]: crate::platform::Platform::export
#[cfg(target_os = "android")]
#[expect(
    clippy::needless_pass_by_value,
    reason = "as the other platforms' one, which moves it"
)]
fn choose(_ctx: &Context, _zip: bool, name: String) -> Option<Receiver<Option<PathBuf>>> {
    clear_temp();
    let dir = temp_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let (tx, rx) = mpsc::channel();
    tx.send(Some(free_path(&dir, &format!("{name}.zip"))))
        .ok()?;
    Some(rx)
}

/// Hands a finished export to the system's picker on Android.
fn hand_out(path: &std::path::Path) {
    #[cfg(target_os = "android")]
    if let Some(platform) = crate::platform::get() {
        platform.export(path, crate::platform::ExportTo::Chosen);
    }
    #[cfg(not(target_os = "android"))]
    let _ = path;
}

/// Reads the history and lists what is to be downloaded first.
fn prepare(
    ctx: &Context,
    loaded: Loaded,
    form: &Form,
    prefs: FilePrefs,
) -> Option<Receiver<Prepared>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    let options = form.options(&loaded);
    let download = form.download;
    std::thread::Builder::new()
        .name("zalor-export-prepare".into())
        .spawn(move || {
            let mut loaded = loaded;
            loaded.history_use = Some(zalor_model::storage::use_history(&loaded.uid));
            let mut wanted = VecDeque::new();
            let mut messages = 0u64;
            {
                let source = AppSource::new(&loaded, LOCAL.get().copied());
                let mut seen = HashSet::new();
                for chat in &loaded.chats {
                    for m in source.chat(&chat.id).iter() {
                        let ts = m.ts.millis();
                        if options.from.is_some_and(|f| ts < f)
                            || options.to.is_some_and(|t| ts >= t)
                        {
                            continue;
                        }
                        messages += 1;
                        if download
                            && let Some((url, name)) =
                                wanted_download(&m.body, options.include, &prefs, chat.protected)
                            && zalor_export::Source::local_file(&source, &url).is_none()
                            && seen.insert(url.clone())
                        {
                            wanted.push_back((url, name));
                        }
                    }
                }
            }
            let f = options.formats;
            let total =
                messages * u64::from(u8::from(f.html) + u8::from(f.text) + u8::from(f.json));
            let _ = tx.send(Prepared {
                loaded,
                wanted,
                total,
            });
            ctx.request_repaint();
        })
        .ok()
        .map(|_| rx)
}

/// Gives the finished files their names, unless the account has signed out.
fn commit(
    local: Option<LocalData>,
    uid: &str,
    session: u64,
    publish: &mut zalor_export::Publish<'_>,
) -> std::io::Result<()> {
    let Some(local) = local else {
        return publish();
    };
    let mut done = Ok(());
    if (local.commit)(uid, session, &mut || done = publish()) {
        done
    } else {
        Err(std::io::Error::other("signed out"))
    }
}

/// Whether the sign-in `who` still stands.
fn stands((uid, session): &(String, u64)) -> bool {
    LOCAL.get().is_none_or(|l| (l.session)(uid) == *session)
}

fn write(ctx: &Context, loaded: Loaded, form: &Form, path: PathBuf, total: u64) -> Option<Writing> {
    write_with(ctx, loaded, form, path, total, LOCAL.get().copied())
}

pub(super) fn write_with(
    ctx: &Context,
    loaded: Loaded,
    form: &Form,
    path: PathBuf,
    total: u64,
    local: Option<LocalData>,
) -> Option<Writing> {
    let cancel = Arc::new(AtomicBool::new(false));
    let who = (loaded.uid.clone(), loaded.session);
    // At the sign-out itself: no frame may be drawn for a while.
    if let Some(local) = local {
        (local.watch)(&who.0, who.1, &cancel);
    }
    let progress = Arc::new(Mutex::new(Progress::default()));
    let (tx, done) = mpsc::channel();
    let options = form.options(&loaded);
    let target = if form.zip {
        Target::Zip {
            path,
            password: form.password(),
        }
    } else {
        Target::Folder(path)
    };
    let words = UiWords(language());
    let ctx = ctx.clone();
    let (stop, shared) = (cancel.clone(), progress.clone());
    std::thread::Builder::new()
        .name("zalor-export".into())
        .spawn(move || {
            let source = AppSource::new(&loaded, local);
            let repaint = ctx.clone();
            let result = zalor_export::run_committed(
                &source,
                &words,
                &loaded.chats,
                &options,
                &target,
                Watch {
                    cancel: &stop,
                    progress: &mut |p| {
                        *shared.lock().unwrap_or_else(PoisonError::into_inner) = p;
                        repaint.request_repaint();
                    },
                },
                |publish| commit(local, &loaded.uid, loaded.session, publish),
            );
            let _ = tx.send(result.map_err(|e| e.to_string()));
            ctx.request_repaint();
        })
        .ok()
        .map(|_| Writing {
            cancel,
            who,
            progress,
            total,
            done,
        })
}

impl ExportUi {
    /// Opens the dialog for `chat`, or for a choice of chats.
    pub(crate) fn open(&mut self, chat: Option<ConvId>) {
        if self.dialog.is_none() {
            self.dialog = Some(Dialog {
                form: Form::new(chat),
                stage: Stage::Form,
                asked: false,
            });
        }
    }

    /// Another account or none: the dialog, its job and the Android copy go.
    pub(crate) fn reset(&mut self) {
        self.close();
        self.account = None;
        clear_temp();
    }

    /// The app is locked: the hidden chats' PIN is asked again.
    pub(crate) fn lock(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            dialog.form.pin.clear();
        }
    }

    fn close(&mut self) {
        if let Some(Dialog {
            stage: Stage::Writing(job, _),
            ..
        }) = &self.dialog
        {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.dialog = None;
    }

    /// Draws the dialog and moves its job along.
    pub(crate) fn show(&mut self, ctx: &Context, core: &mut ModelCore, prefs: &FilePrefs) {
        let account = core
            .state()
            .account()
            .map(|a| a.user_id.as_str().to_owned());
        if account != self.account {
            // Signed out or another account: nothing of the last one stays.
            if self.account.is_some() {
                self.reset();
            }
            self.account = account;
        }
        if self.account.is_none() {
            self.dialog = None;
        }
        if self.dialog.is_none() {
            return;
        }
        self.advance(ctx, core, prefs);
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if !dialog.asked {
            dialog.asked = true;
            if let Some(command) = core.state_mut().request_sharing() {
                core.dispatch_all(Some(command));
            }
        }
        let state = core.state();
        let choice = match &dialog.stage {
            Stage::Form | Stage::Choosing(_) => {
                let blocked = dialog.form.blocked(state);
                let ready = matches!(dialog.stage, Stage::Form) && blocked.is_none();
                // The form says it itself while there is nothing else in it.
                let note = blocked.filter(|_| !state.hidden_withheld()).map(t_dyn);
                let (choice, ()) =
                    ConfirmDialog::new("zalor-export", t("export.title"), t("export.start"))
                        .width(WIDTH)
                        .note(note)
                        .enabled(ready)
                        .show(ctx, |ui| form_ui(ui, state, &mut dialog.form));
                choice
            }
            Stage::Done(message) => {
                let (choice, ()) =
                    ConfirmDialog::new("zalor-export", t("export.title"), t("common.close"))
                        .width(WIDTH)
                        .cancel_label(t("export.again"))
                        .show(ctx, |ui| {
                            ui.add(egui::Label::new(message.as_str()).wrap());
                        });
                match choice {
                    Some(Choice::Cancel) => {
                        dialog.stage = Stage::Form;
                        None
                    }
                    other => other.map(|_| Choice::Cancel),
                }
            }
            busy => {
                let (line, fraction) = running(busy);
                let (choice, ()) =
                    ConfirmDialog::new("zalor-export", t("export.title"), t("export.start"))
                        .width(WIDTH)
                        .enabled(false)
                        .busy(true)
                        .show(ctx, |ui| {
                            ui.label(line);
                            if let Some(fraction) = fraction {
                                ui.add(egui::ProgressBar::new(fraction));
                            }
                        });
                choice
            }
        };
        match choice {
            Some(Choice::Cancel) => self.close(),
            Some(Choice::Confirm) => {
                if matches!(dialog.stage, Stage::Form)
                    && let Some(chosen) = choose(ctx, dialog.form.zip, dialog.form.name(state))
                {
                    dialog.stage = Stage::Choosing(chosen);
                }
            }
            None => {}
        }
    }

    /// Moves to the next stage when the current one has ended.
    fn advance(&mut self, ctx: &Context, core: &mut ModelCore, prefs: &FilePrefs) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let now = ctx.input(|i| i.time);
        let failed = || Stage::Done(t("export.failed").to_owned());
        let next = match &mut dialog.stage {
            Stage::Choosing(chosen) => match chosen.try_recv() {
                Ok(Some(path)) => {
                    let convs: Vec<ConvId> = dialog.form.selected.iter().cloned().collect();
                    let mut loaded = Loaded::take(core.state(), &convs);
                    loaded.session = LOCAL.get().map_or(0, |l| (l.session)(&loaded.uid));
                    Some(
                        prepare(ctx, loaded, &dialog.form, prefs.clone())
                            .map_or_else(failed, |rx| Stage::Preparing(rx, path)),
                    )
                }
                Ok(None) | Err(TryRecvError::Disconnected) => Some(Stage::Form),
                Err(TryRecvError::Empty) => None,
            },
            Stage::Preparing(prepared, path) => match prepared.try_recv() {
                Ok(prepared) => Some(Stage::Downloading {
                    count: prepared.wanted.len(),
                    prepared: Box::new(prepared),
                    path: path.clone(),
                    current: None,
                    next_at: now,
                }),
                Err(TryRecvError::Disconnected) => Some(failed()),
                Err(TryRecvError::Empty) => None,
            },
            Stage::Downloading {
                prepared,
                path,
                current,
                next_at,
                ..
            } => {
                if let Some((url, since)) = current
                    && (core.state().kept(url).is_some() || now - *since > DOWNLOAD_TIMEOUT)
                {
                    *current = None;
                    *next_at = now + DOWNLOAD_GAP;
                }
                if current.is_some() {
                    ctx.request_repaint_after(std::time::Duration::from_millis(500));
                    None
                } else if prepared.wanted.is_empty() {
                    let loaded = std::mem::take(&mut prepared.loaded);
                    let path = path.clone();
                    Some(
                        write(ctx, loaded, &dialog.form, path.clone(), prepared.total)
                            .map_or_else(failed, |job| Stage::Writing(job, path)),
                    )
                } else if now < *next_at {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(*next_at - now));
                    None
                } else {
                    if let Some((url, name)) = prepared.wanted.pop_front() {
                        // What the model has already is found through its path.
                        if let Some(command) = core.state_mut().keep_file(&url, &name) {
                            core.dispatch_all(Some(command));
                            *current = Some((url, now));
                        }
                    }
                    ctx.request_repaint();
                    None
                }
            }
            Stage::Writing(job, path) => match job.done.try_recv() {
                Ok(Ok(summary)) => {
                    // Not to another app once the account is gone.
                    if stands(&job.who) {
                        hand_out(path);
                    }
                    Some(Stage::Done(done_text(summary, path)))
                }
                Ok(Err(error)) => Some(Stage::Done(tf("export.error", &[("e", &error)]))),
                Err(TryRecvError::Disconnected) => Some(failed()),
                Err(TryRecvError::Empty) => None,
            },
            Stage::Form | Stage::Done(_) => None,
        };
        if let Some(next) = next {
            dialog.stage = next;
            ctx.request_repaint();
        }
    }
}

/// The line and the progress of a running stage.
fn running(stage: &Stage) -> (String, Option<f32>) {
    #[expect(clippy::cast_precision_loss, reason = "a progress bar")]
    let part = |done: u64, total: u64| (total > 0).then_some(done as f32 / total as f32);
    match stage {
        Stage::Downloading {
            prepared, count, ..
        } if *count > 0 => {
            let done = count - prepared.wanted.len();
            (
                tf(
                    "export.downloading",
                    &[("done", &done.to_string()), ("total", &count.to_string())],
                ),
                part(done as u64, *count as u64),
            )
        }
        Stage::Writing(job, _) => {
            let p = *job.progress.lock().unwrap_or_else(PoisonError::into_inner);
            (t("export.writing").to_owned(), part(p.done, job.total))
        }
        _ => (t("export.preparing").to_owned(), None),
    }
}

fn done_text(summary: Summary, path: &std::path::Path) -> String {
    let mut lines = vec![tf("export.done", &[("n", &summary.messages.to_string())])];
    if !cfg!(target_os = "android") {
        lines.push(path.display().to_string());
    }
    if summary.missing > 0 {
        lines.push(tf("export.missing", &[("n", &summary.missing.to_string())]));
    }
    if summary.encrypted > 0 {
        let n = summary.encrypted.to_string();
        lines.push(tf("export.missing_encrypted", &[("n", &n)]));
    }
    lines.join("\n")
}

fn caption(ui: &mut Ui, line: &str) {
    let p = theme::palette(ui);
    ui.add(
        egui::Label::new(
            RichText::new(line)
                .size(crate::theme::scaled(text::CAPTION))
                .color(p.text_secondary),
        )
        .wrap(),
    );
}

fn check(ui: &mut Ui, id: &str, on: &mut bool, label: &str) {
    if Checkbox::new(Id::NULL.with(id), *on, label)
        .show_row(ui, None)
        .clicked()
    {
        *on = !*on;
    }
}

/// How long a guess at a password takes, roughly. A zip's key derivation is weak (PBKDF2
/// with 1000 rounds), so the marks are high.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strength {
    Weak,
    Fair,
    Strong,
}

impl Strength {
    fn key(self) -> &'static str {
        match self {
            Self::Weak => "sec_zip.weak",
            Self::Fair => "sec_zip.fair",
            Self::Strong => "sec_zip.strong",
        }
    }
}

fn strength(password: &str) -> Strength {
    let has = |f: fn(char) -> bool| password.chars().any(f);
    let pool: u32 = [
        (has(|c| c.is_ascii_lowercase()), 26),
        (has(|c| c.is_ascii_uppercase()), 26),
        (has(|c| c.is_ascii_digit()), 10),
        (has(|c| !c.is_ascii_alphanumeric()), 33),
    ]
    .into_iter()
    .filter_map(|(used, size)| used.then_some(size))
    .sum();
    let length = password.chars().count();
    let distinct = password.chars().collect::<HashSet<_>>().len();
    // Repeating a few characters adds little.
    let counted = u32::try_from(length.min(distinct * 2)).unwrap_or(u32::MAX);
    let bits = f64::from(counted) * f64::from(pool.max(1)).log2();
    if bits < 60.0 || length < 12 {
        Strength::Weak
    } else if bits < 80.0 {
        Strength::Fair
    } else {
        Strength::Strong
    }
}

/// The chats to pick from; hidden ones only once their PIN is typed.
fn chat_list(ui: &mut Ui, state: &State, form: &mut Form) {
    let unlocked = state.is_hidden_pin(&form.pin);
    TextField::search("zalor-export-search", &mut form.search)
        .hint(t("export.search"))
        .show(ui);
    let needle = form.search.to_lowercase();
    let mut chats: Vec<_> = state
        .conversations()
        .filter(|c| unlocked || !state.is_hidden(&c.id))
        .filter(|c| needle.is_empty() || c.name.to_lowercase().contains(&needle))
        .collect();
    chats.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    if !unlocked {
        form.selected.retain(|c| !state.is_hidden(c));
    }
    let row = crate::input_mode::target(ui.ctx(), crate::tokens::size::BUTTON);
    let scrolled = ScrollArea::vertical()
        .id_salt("zalor-export-chats")
        .max_height(LIST_HEIGHT)
        .auto_shrink([false, true])
        .show_rows(ui, row, chats.len(), |ui, rows| {
            for c in &chats[rows] {
                let on = form.selected.contains(&c.id);
                let id = Id::NULL.with(("export-chat", c.id.as_str()));
                if Checkbox::new(id, on, &c.name).show_row(ui, None).clicked() {
                    if on {
                        form.selected.remove(&c.id);
                    } else {
                        form.selected.insert(c.id.clone());
                    }
                }
            }
        });
    finger_scroll(ui, &scrolled);
    caption(
        ui,
        &tf(
            "export.selected",
            &[("n", &form.selected.len().to_string())],
        ),
    );
}

fn form_ui(ui: &mut Ui, state: &State, form: &mut Form) {
    if state.hidden_withheld() {
        caption(ui, t("export.hidden_unknown"));
        return;
    }
    if state.sharing_read() == Some(false) {
        let p = theme::palette(ui);
        let line = RichText::new(t("export.sharing_unknown")).color(p.error);
        ui.add(egui::Label::new(line).wrap());
    }
    if form.single.is_none() {
        chat_list(ui, state, form);
    }
    // The PIN unlocks hidden chats for the list, and confirms a hidden chat opened directly.
    let has_pin = matches!(state.hidden_pin(), zalor_model::HiddenPin::Set(_));
    if form.needs_pin(state) || (form.single.is_none() && has_pin) {
        TextField::new("zalor-export-pin", &mut form.pin)
            .submits()
            .hint(t("export.pin"))
            .password()
            .char_limit(4)
            .show(ui);
    }
    ui.add_space(space::M);
    caption(ui, t("export.range"));
    TextField::new("zalor-export-from", &mut form.from)
        .hint(t("export.from"))
        .kind(crate::keyboard::Kind::Date)
        .show(ui);
    TextField::new("zalor-export-to", &mut form.to)
        .hint(t("export.to"))
        .kind(crate::keyboard::Kind::Date)
        .show(ui);
    if !form.dates_ok() {
        caption(ui, t("export.bad_date"));
    } else if let Some(said) = form.understood() {
        caption(ui, &said);
    }
    ui.add_space(space::M);
    caption(ui, t("export.formats"));
    check(ui, "export-html", &mut form.formats.html, t("export.html"));
    check(ui, "export-text", &mut form.formats.text, t("export.text"));
    check(ui, "export-json", &mut form.formats.json, "JSON");
    ui.add_space(space::M);
    caption(ui, t("export.include"));
    let include = &mut form.include;
    check(
        ui,
        "export-pictures",
        &mut include.pictures,
        t("export.pictures"),
    );
    check(ui, "export-videos", &mut include.videos, t("export.videos"));
    check(ui, "export-voice", &mut include.voice, t("export.voices"));
    check(ui, "export-files", &mut include.files, t("export.files"));
    caption(ui, t("export.on_device"));
    check(
        ui,
        "export-download",
        &mut form.download,
        t("export.download"),
    );
    check(
        ui,
        "export-initials",
        &mut form.initials,
        t("export.initials"),
    );
    ui.add_space(space::M);
    if !cfg!(target_os = "android") {
        for (zip, label) in [(false, "export.folder"), (true, "export.zip")] {
            let id = Id::NULL.with(label);
            if Radio::new(id, form.zip == zip, t(label)).show(ui).clicked() {
                form.zip = zip;
            }
        }
    }
    if form.zip {
        TextField::new("zalor-export-password", &mut form.password)
            .submits()
            .hint(t("export.password"))
            .password()
            .show(ui);
        if !form.password.is_empty() {
            caption(ui, t(strength(&form.password).key()));
            caption(ui, t("export.password_note"));
        }
    }
    if form.password().is_none() {
        caption(ui, t("export.not_encrypted"));
    }
    if form.warns_encrypted(state) {
        let p = theme::palette(ui);
        ui.add(egui::Label::new(RichText::new(t("export.e2ee_warning")).color(p.error)).wrap());
        check(
            ui,
            "export-e2ee-ok",
            &mut form.unencrypted_ok,
            t("export.e2ee_ok"),
        );
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_export_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut export = ExportUi::default();
        export.open(None);
        fits_a_finger("zalor-export", |ui| {
            export.show(ui.ctx(), &mut core, &FilePrefs::default());
        });
    }
}

#[cfg(test)]
mod strength_tests {
    use super::*;

    #[test]
    fn the_dialog_shows_the_strength_of_a_zip_password() {
        crate::i18n::set_language(crate::i18n::Lang::En);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let state = State::default();
        let mut form = Form::new(None);
        form.zip = true;
        form.password = "short".into();
        let mut shown = String::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 2000.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| form_ui(ui, &state, &mut form));
        output.textures_delta.clear();
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                shown.push_str(&text.galley.job.text);
                shown.push('\n');
            }
        }
        assert!(shown.contains("Password strength: weak"), "{shown}");
    }

    #[test]
    fn short_and_repeated_passwords_are_weak() {
        for weak in ["a", "12345678", "Tr0ub4dor&3", "aaaaaaaaaaaaaaaaaaaaaaaa"] {
            assert_eq!(strength(weak), Strength::Weak, "{weak}");
        }
        assert_eq!(strength("lanhuongbien"), Strength::Weak);
        assert_eq!(strength("lanhuongbienxanh"), Strength::Fair);
        assert_eq!(strength("four unrelated common words"), Strength::Strong);
    }
}
