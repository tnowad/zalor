//! Files moving between the chat and the desktop: the context-menu actions on a received file or
//! picture ("Save as...", "Copy image", "Show in folder", "Open with..."), the remembered dialog
//! folder and file URIs pasted from a file manager.
//!
//! The actions work on the downloaded copy: [`FileJobs::request`] downloads the file into the
//! downloads folder (`Command::SaveFile`) unless this session already did, and
//! [`FileJobs::poll`], run every frame, carries the action out once the model reports where the
//! download landed (`State::downloaded_path`).
//!
//! Dragging a file out of a message to another app is not offered: winit has no API to start a
//! drag source (only to receive drops), so these menu items stand in for it.

pub mod last_dir;
mod portal;

/// Where the calendar file of a reminder is written: `zalor-reminder-<pid>.ics`, which sign-out
/// removes.
#[must_use]
pub fn calendar_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from)
}

/// Writes a new file that only this user can read: without a runtime folder, a reminder goes
/// into the shared temporary folder.
fn write_own(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(data)
}

/// The calendar file of a reminder, written into `dir`.
fn write_calendar(dir: &std::path::Path, ics: &str) -> std::io::Result<PathBuf> {
    let path = dir.join(format!("zalor-reminder-{}.ics", std::process::id()));
    // `create_new` does not follow a link somebody else put there.
    let _ = std::fs::remove_file(&path);
    write_own(&path, ics.as_bytes())?;
    Ok(path)
}

/// Writes `ics` to a new file of this user's and opens it in the calendar app.
pub(crate) fn open_calendar_file(ics: &str) -> std::io::Result<()> {
    let path = write_calendar(&calendar_dir(), ics)?;
    match crate::platform::get() {
        Some(platform) => platform.open_file(&path),
        None => portal::open(&path),
    }
    Ok(())
}
pub mod uri;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use egui::Context;
use zalor_model::{AdminCommand, Command, ConvId, State, UserId};

use crate::i18n::{t, tf};
use crate::platform::{ExportTo, Notice, Platform};

/// What the context menu asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    SaveAs,
    OpenWith,
    ShowInFolder,
    CopyImage,
    /// Starts dragging the file to another app (Android, mouse).
    DragOut,
    /// Read the QR codes in the picture.
    ScanQr,
    /// Make the picture the open group's avatar.
    GroupAvatar,
    /// Scan the sheet of paper in the picture, to send it to the open conversation.
    ScanDocument,
    /// Make a sticker of the picture.
    MakeSticker,
    /// The rest are offered where there is a [`Platform`] (a phone).
    Share,
    SaveToGallery,
    SaveToDownloads,
}

/// What to do with the file once it is on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Job {
    /// Put the file at this path (chosen in the save dialog).
    SaveAs(PathBuf),
    OpenWith,
    ShowInFolder,
    CopyImage,
    /// Starts dragging the file to another app (Android, mouse).
    DragOut,
    ScanQr,
    GroupAvatar(ConvId),
    Share,
    /// Hand the file to [`Platform::export`].
    Export(ExportTo),
    /// Open the picture in the photo editor, to send it to this conversation.
    Edit(ConvId),
    /// Open the picture in the document scanner, for this conversation.
    Scan(ConvId),
    /// Open the picture in the sticker maker, for the account that asked.
    MakeSticker(UserId),
}

struct Pending {
    url: String,
    job: Job,
    /// This job started the download, so the file in the downloads folder is a stray copy a
    /// "Save as" may move rather than copy.
    fresh: bool,
}

type SaveAnswer = Option<PathBuf>;

/// Context-menu file actions in progress.
pub struct FileJobs {
    platform: Option<Arc<dyn Platform>>,
    dialogs: Vec<(String, String, Receiver<SaveAnswer>)>,
    pending: Vec<Pending>,
    /// Set on a chat's own window (a head or bubble): results are that window's notices, which
    /// name no file, and not the model's banner.
    chat: Option<ConvId>,
}

impl Default for FileJobs {
    fn default() -> Self {
        Self {
            platform: crate::platform::get(),
            dialogs: Vec::new(),
            pending: Vec::new(),
            chat: None,
        }
    }
}

impl FileJobs {
    /// Drops the save dialogs and jobs of the account that is leaving.
    pub(crate) fn forget(&mut self) {
        self.dialogs.clear();
        self.pending.clear();
    }

    /// This one is the window of `conv` alone.
    pub(crate) fn of_chat(&mut self, conv: &ConvId) {
        self.chat = Some(conv.clone());
    }

    /// Says a result: `text` in the main window, `notice` in a chat's own window.
    fn say(&self, state: &mut State, text: &str, notice: Notice) {
        match &self.chat {
            Some(chat) => crate::platform::deliver_notice(Some(chat.clone()), notice),
            None => tell(state, text),
        }
    }

    /// Whether a save, open or share is still waiting for its file.
    pub(crate) fn unfinished(&self) -> bool {
        !self.dialogs.is_empty()
            || self.pending.iter().any(|p| {
                matches!(
                    p.job,
                    Job::SaveAs(_) | Job::Export(_) | Job::Share | Job::OpenWith
                )
            })
    }

    /// "Save to Downloads": the download itself, or on a phone (where the app's downloads are
    /// private) a copy in the phone's Downloads folder.
    pub(crate) fn download_to_folder(
        &mut self,
        state: &mut State,
        url: &str,
        name: &str,
    ) -> Option<Command> {
        if self.platform.is_some() {
            self.request(state, url, name, FileAction::SaveToDownloads)
        } else {
            state.save_file(url, name)
        }
    }

    /// Starts `action` on the file at `url`; returns the download to dispatch when it is needed.
    pub fn request(
        &mut self,
        state: &mut State,
        url: &str,
        name: &str,
        action: FileAction,
    ) -> Option<Command> {
        let job = match action {
            FileAction::SaveAs if self.platform.is_some() => Job::Export(ExportTo::Chosen),
            FileAction::SaveToGallery => Job::Export(ExportTo::Gallery),
            FileAction::SaveToDownloads => Job::Export(ExportTo::Downloads),
            FileAction::Share => Job::Share,
            FileAction::SaveAs => {
                if !self.dialogs.iter().any(|(u, ..)| u == url) {
                    self.dialogs
                        .push((url.to_owned(), name.to_owned(), spawn_save(name)));
                }
                return None;
            }
            FileAction::OpenWith => Job::OpenWith,
            FileAction::ShowInFolder => Job::ShowInFolder,
            FileAction::CopyImage => Job::CopyImage,
            FileAction::DragOut => Job::DragOut,
            FileAction::ScanQr => Job::ScanQr,
            FileAction::GroupAvatar => Job::GroupAvatar(state.active()?.clone()),
            FileAction::ScanDocument => Job::Scan(state.active()?.clone()),
            FileAction::MakeSticker => Job::MakeSticker(state.account()?.user_id.clone()),
        };
        self.begin(state, url, name, job)
    }

    /// Downloads the picture at `url` if needed, then hands it to the photo editor
    /// ([`take_edit_request`]).
    pub(crate) fn request_edit(
        &mut self,
        state: &mut State,
        url: &str,
        name: &str,
        conv: ConvId,
    ) -> Option<Command> {
        self.begin(state, url, name, Job::Edit(conv))
    }

    fn begin(&mut self, state: &mut State, url: &str, name: &str, job: Job) -> Option<Command> {
        let have = state
            .downloaded_path(url)
            .is_some_and(|p| Path::new(p).is_file());
        let command = if have || state.is_downloading(url) {
            None
        } else {
            state.save_file(url, name)
        };
        let fresh = command.is_some();
        self.pending.push(Pending {
            url: url.to_owned(),
            job,
            fresh,
        });
        command
    }

    /// Runs every frame: answers from save dialogs, and jobs whose download finished.
    pub fn poll(&mut self, ctx: &Context, state: &mut State) -> Vec<Command> {
        let mut commands = Vec::new();
        if self.platform.is_some() && self.chat.is_none() {
            let notices = crate::platform::take_notices();
            if !notices.is_empty() {
                ctx.request_repaint();
            }
            for notice in notices {
                tell(state, notice.text());
            }
        }
        let mut answered = Vec::new();
        for (i, (_, _, rx)) in self.dialogs.iter().enumerate() {
            match rx.try_recv() {
                Ok(dest) => answered.push((i, dest)),
                Err(TryRecvError::Disconnected) => answered.push((i, None)),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        for (i, dest) in answered.into_iter().rev() {
            let (url, name, _) = self.dialogs.remove(i);
            if let Some(dest) = dest {
                last_dir::remember(&dest);
                commands.extend(self.begin(state, &url, &name, Job::SaveAs(dest)));
            }
        }
        let mut waiting = Vec::new();
        for p in std::mem::take(&mut self.pending) {
            if state.is_downloading(&p.url) {
                waiting.push(p);
                continue;
            }
            // A failed download leaves no path (and the model already reports the error, but
            // only in the main window).
            let Some(path) = state.downloaded_path(&p.url).map(PathBuf::from) else {
                if let Some(chat) = &self.chat {
                    crate::platform::deliver_notice(Some(chat.clone()), Notice::SaveFailed);
                }
                continue;
            };
            if let Job::GroupAvatar(conv) = &p.job {
                match std::fs::read(&path) {
                    Ok(image) => commands.extend(state.admin_command(AdminCommand::SetAvatar {
                        conv: conv.clone(),
                        image,
                    })),
                    Err(e) => {
                        let text = tf("files.err", &[("e", &e.to_string())]);
                        self.say(state, &text, Notice::SaveFailed);
                    }
                }
                continue;
            }
            match run(ctx, self.platform.as_deref(), &p, &path) {
                Ok(Some(info)) => {
                    let notice = match p.job {
                        Job::CopyImage => Notice::Copied,
                        _ => Notice::Saved,
                    };
                    self.say(state, &info, notice);
                }
                Ok(None) => {}
                Err(e) => {
                    let text = tf("files.err", &[("e", e.as_str())]);
                    self.say(state, &text, Notice::SaveFailed);
                }
            }
        }
        if !waiting.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        self.pending = waiting;
        commands
    }
}

/// How many results the banner holds at once.
const TOLD: usize = 4;

/// Adds `text` to the info banner: one result does not hide another.
fn tell(state: &mut State, text: &str) {
    let mut lines: Vec<&str> = state.info().map_or_else(Vec::new, |i| i.lines().collect());
    if lines.contains(&text) {
        return;
    }
    lines.push(text);
    let from = lines.len().saturating_sub(TOLD);
    let all = lines[from..].join("\n");
    state.set_info(all);
}

fn edit_request_id() -> egui::Id {
    egui::Id::unique("zalor-edit-file")
}

/// The downloaded picture waiting to be opened in the photo editor, if any.
pub(crate) fn take_edit_request(ctx: &Context) -> Option<(ConvId, PathBuf)> {
    ctx.data_mut(|d| d.remove_temp(edit_request_id()))
}

fn scan_request_id() -> egui::Id {
    egui::Id::unique("zalor-scan-file")
}

/// The downloaded picture waiting to be opened in the document scanner, if any.
pub(crate) fn take_scan_request(ctx: &Context) -> Option<(ConvId, PathBuf)> {
    ctx.data_mut(|d| d.remove_temp(scan_request_id()))
}

/// Carries out `p.job` on the downloaded file; the banner text to show, if any.
fn run(
    ctx: &Context,
    platform: Option<&dyn Platform>,
    p: &Pending,
    path: &Path,
) -> Result<Option<String>, String> {
    match &p.job {
        Job::Export(to) => {
            if let Some(platform) = platform {
                platform.export(path, *to);
            }
            Ok(None)
        }
        // A phone has no folder to show: the file is offered to other apps instead.
        Job::Share | Job::ShowInFolder if platform.is_some() => {
            if let Some(platform) = platform {
                platform.share_file(path);
            }
            Ok(None)
        }
        Job::OpenWith if platform.is_some() => {
            if let Some(platform) = platform {
                platform.open_file(path);
            }
            Ok(None)
        }
        Job::SaveAs(dest) => {
            save_as(path, dest, p.fresh)?;
            Ok(Some(tf(
                "files.saved",
                &[("path", &dest.to_string_lossy())],
            )))
        }
        Job::OpenWith => {
            portal::open_with(path);
            Ok(None)
        }
        Job::ShowInFolder => {
            portal::show_in_folder(path);
            Ok(None)
        }
        // Sent by [`FileJobs::poll`], which has the state.
        // `Share` is only asked for with a platform.
        Job::GroupAvatar(_) | Job::Share => Ok(None),
        Job::DragOut => {
            if let Some(platform) = platform {
                platform.drag_out(crate::platform::outward::Dragged::File(path.to_path_buf()));
            }
            Ok(None)
        }
        Job::CopyImage => {
            ctx.copy_image(read_image(path)?);
            Ok(Some(t("files.image_copied").to_owned()))
        }
        Job::Edit(conv) => {
            let request = (conv.clone(), path.to_path_buf());
            ctx.data_mut(|d| d.insert_temp(edit_request_id(), request));
            ctx.request_repaint();
            Ok(None)
        }
        Job::Scan(conv) => {
            let request = (conv.clone(), path.to_path_buf());
            ctx.data_mut(|d| d.insert_temp(scan_request_id(), request));
            ctx.request_repaint();
            Ok(None)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Job::MakeSticker(account) => {
            crate::sticker_store_dialog::request_make_from(ctx, account.clone(), path.into());
            ctx.request_repaint();
            Ok(None)
        }
        #[cfg(target_arch = "wasm32")]
        Job::MakeSticker(_) => Ok(None),
        Job::ScanQr => {
            crate::qr_scan::report(ctx, crate::qr_scan::ScanResult::of_file(path));
            Ok(None)
        }
    }
}

/// `from` to `to`: moved when `fresh` (it only exists for this save), else copied. Never leaves a
/// half-written destination behind a failed rename across file systems.
fn save_as(from: &Path, to: &Path, fresh: bool) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    if !(fresh && std::fs::rename(from, to).is_ok()) {
        std::fs::copy(from, to).map_err(|e| format!("{}: {e}", to.display()))?;
        if fresh {
            let _ = std::fs::remove_file(from);
        }
    }
    // Not left to the copy: the download may be from before files were marked.
    zalor_model::origin::mark_received(to);
    Ok(())
}

/// The picture at `path` as an egui image for the clipboard.
fn read_image(path: &Path) -> Result<egui::ColorImage, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let img = crate::picture::decode(&bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    if size[0] == 0 || size[1] == 0 {
        return Err(crate::i18n::t("err.picture_empty").to_owned());
    }
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// The native save dialog on a thread (empty answer when cancelled), starting in the last folder.
#[cfg(not(target_os = "android"))]
fn spawn_save(name: &str) -> Receiver<SaveAnswer> {
    let (tx, rx) = mpsc::channel();
    let name = name.to_owned();
    let spawned = std::thread::Builder::new()
        .name("zalor-save-dialog".into())
        .spawn(move || {
            let mut dialog = rfd::FileDialog::new()
                .set_title(t("files.save_as_title"))
                .set_file_name(name);
            if let Some(dir) = last_dir::get() {
                dialog = dialog.set_directory(dir);
            }
            let _ = tx.send(dialog.save_file());
        });
    if let Err(e) = spawned {
        log::warn!("cannot open the save dialog: {e}");
    }
    rx
}

/// Android saves through [`Platform::export`]; without one the request is dropped.
#[cfg(target_os = "android")]
fn spawn_save(_name: &str) -> Receiver<SaveAnswer> {
    mpsc::channel().1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_result_does_not_hide_another() {
        let mut state = State::default();
        for text in ["a", "b", "a", "c", "d", "e"] {
            tell(&mut state, text);
        }
        assert_eq!(state.info(), Some("b\nc\nd\ne"));
    }
    use zalor_model::{Account, ClientEvent, UserId};

    fn signed_in() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "T".into(),
            phone: None,
            avatar_url: None,
        }));
        s
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zalor-files-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_job_waits_for_the_download_then_runs() {
        let dir = tmp("job");
        let (src, dest) = (dir.join("dl.bin"), dir.join("chosen.bin"));
        std::fs::write(&src, "data").unwrap();
        let ctx = Context::default();
        let mut state = signed_in();
        let mut jobs = FileJobs::default();

        let cmd = jobs.begin(
            &mut state,
            "https://x/a",
            "a.bin",
            Job::SaveAs(dest.clone()),
        );
        assert!(matches!(cmd, Some(Command::SaveFile { .. })));
        assert!(jobs.poll(&ctx, &mut state).is_empty());
        assert!(!dest.exists(), "still downloading");

        state.apply(ClientEvent::FileDownloaded {
            url: "https://x/a".into(),
            path: src.to_string_lossy().into_owned(),
            opened: false,
        });
        jobs.poll(&ctx, &mut state);
        assert_eq!(std::fs::read(&dest).unwrap(), b"data");
        assert!(!src.exists(), "a fresh download is moved, not left behind");
        assert!(zalor_model::origin::probe::marked(&dest));
        assert!(state.info().is_some_and(|i| i.contains("chosen.bin")));
        assert!(jobs.pending.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_existing_download_is_reused_and_copied() {
        let dir = tmp("reuse");
        let (src, dest) = (dir.join("dl.bin"), dir.join("copy.bin"));
        std::fs::write(&src, "data").unwrap();
        let ctx = Context::default();
        let mut state = signed_in();
        let url = "https://x/b";
        state.apply(ClientEvent::FileDownloaded {
            url: url.into(),
            path: src.to_string_lossy().into_owned(),
            opened: false,
        });
        let mut jobs = FileJobs::default();
        assert!(
            jobs.begin(&mut state, url, "b.bin", Job::SaveAs(dest.clone()))
                .is_none(),
            "no second download"
        );
        jobs.poll(&ctx, &mut state);
        assert_eq!(std::fs::read(&dest).unwrap(), b"data");
        assert!(src.exists(), "the earlier download is kept");
        assert!(zalor_model::origin::probe::marked(&dest));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn with_a_platform_the_actions_go_to_it() {
        let dir = tmp("platform");
        let src = dir.join("a.jpg");
        std::fs::write(&src, "data").unwrap();
        let ctx = Context::default();
        let mut state = signed_in();
        let url = "https://x/p";
        state.apply(ClientEvent::FileDownloaded {
            url: url.into(),
            path: src.to_string_lossy().into_owned(),
            opened: false,
        });
        let platform = Arc::new(crate::platform::tests::Recorder::default());
        let mut jobs = FileJobs {
            platform: Some(platform.clone()),
            ..FileJobs::default()
        };
        for action in [
            FileAction::SaveAs,
            FileAction::SaveToGallery,
            FileAction::OpenWith,
            FileAction::Share,
            FileAction::ShowInFolder,
        ] {
            assert!(jobs.request(&mut state, url, "a.jpg", action).is_none());
        }
        assert!(jobs.download_to_folder(&mut state, url, "a.jpg").is_none());
        jobs.poll(&ctx, &mut state);
        let p = src.display();
        assert_eq!(
            platform.calls(),
            [
                format!("export {p} Chosen"),
                format!("export {p} Gallery"),
                format!("open {p}"),
                format!("share {p}"),
                format!("share {p}"),
                format!("export {p} Downloads"),
            ]
        );
        assert!(jobs.dialogs.is_empty(), "no desktop save dialog");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_download_drops_the_job() {
        let ctx = Context::default();
        let mut state = signed_in();
        let mut jobs = FileJobs::default();
        let url = "https://x/c";
        let cmd = jobs.request(&mut state, url, "c.png", FileAction::CopyImage);
        assert!(cmd.is_some());
        state.apply(ClientEvent::FileFailed {
            url: url.into(),
            reason: "404".into(),
        });
        jobs.poll(&ctx, &mut state);
        assert!(jobs.pending.is_empty());
    }

    #[test]
    fn copy_image_reads_pixels() {
        let dir = tmp("img");
        let p = dir.join("a.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]))
            .save(&p)
            .unwrap();
        let img = read_image(&p).unwrap();
        assert_eq!(img.size, [3, 2]);
        assert_eq!(img.pixels[0], egui::Color32::from_rgb(10, 20, 30));
        assert!(read_image(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(all(test, unix))]
mod rights_tests {
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn a_reminder_file_is_this_users_only() {
        let dir = std::env::temp_dir().join(format!("zalor-ics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = super::write_calendar(&dir, "made up").expect("written");
        let mode = std::fs::metadata(&path)
            .expect("it exists")
            .permissions()
            .mode();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
}
