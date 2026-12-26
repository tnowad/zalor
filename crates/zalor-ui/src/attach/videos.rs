//! Videos, and pictures that are not re-encoded, are looked into before they go, on a thread of
//! their own: whether a video can go as a video message, and whether the location and device
//! details can be removed ([`zalor_video::scrub`]; the client removes them). Where they cannot,
//! the user is asked before anything is sent. What is attached with "Attach a file" goes byte for
//! byte. A folder goes zipped: one with pictures or videos in it is asked about too, and by
//! default they are cleaned as they are zipped.

use std::path::Path;

#[cfg(target_arch = "wasm32")]
use std::path::PathBuf;

#[cfg(target_arch = "wasm32")]
use zalor_model::ConvId;

#[cfg(target_arch = "wasm32")]
use super::AttachUi;
#[cfg(target_arch = "wasm32")]
use crate::model::ModelCore;

/// How the videos were picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Picked {
    /// As photos and videos, dropped, pasted or shared.
    Media,
    /// With "Attach a file".
    Files,
    /// To be edited first.
    Edit,
}

/// Containers that say where a video or picture was taken, and that are cleaned in place.
const CLEANED: &[&str] = &["heic", "heif", "hif", "avif", "jxl", "3gp", "3g2", "3gpp"];
/// Those that may say it and cannot be cleaned here.
const CANNOT: &[&str] = &[
    "mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "mts", "m2ts", "vob", "ogv", "asf", "tif",
    "tiff", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raf",
];

fn extension_in(path: &Path, list: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| list.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Whether `path` could be a video message. There is no player on the web: a video is a file
/// there.
pub(super) fn needs_a_video_look(path: &Path) -> bool {
    cfg!(not(target_arch = "wasm32")) && super::pick::is_video_name(path)
}

/// Whether `path`, sent as a photo or video (not attached as a file), is looked into first.
pub(super) fn needs_a_look(path: &Path) -> bool {
    needs_a_video_look(path)
        || cfg!(not(target_arch = "wasm32"))
            && (extension_in(path, CLEANED) || extension_in(path, CANNOT))
}

#[cfg(target_arch = "wasm32")]
impl AttachUi {
    #[expect(
        clippy::unused_self,
        reason = "the native form keeps what it is reading"
    )]
    pub(super) fn send_videos_at(
        &mut self,
        _: &mut ModelCore,
        _: &ConvId,
        _: Vec<PathBuf>,
        _: Picked,
    ) {
    }

    #[expect(clippy::unused_self, reason = "as above")]
    pub(crate) fn holding_files(&self) -> bool {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use native::{Asking, Probe};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::time::Duration;

    use egui::Context;
    use zalor_model::{ConvId, MediaSource, PickedVideo};

    use super::Picked;
    use crate::attach::AttachUi;
    use crate::attach::pick::{self, MAX_PER_SEND};
    use crate::attach::video_edit::VideoEdit;
    use crate::components::checkbox::Checkbox;
    use crate::components::dialog::{Choice, Footer};
    use crate::i18n::{t, tf};
    use crate::model::ModelCore;
    use crate::tokens::{pad, space};
    use crate::{modal, time_fmt};

    /// What each of the picked videos turned out to be.
    #[derive(Default)]
    struct Found {
        /// Video messages.
        videos: Vec<PickedVideo>,
        /// Video messages once they have been through the editor.
        edit: Vec<PathBuf>,
        /// Videos and pictures that go as files, cleaned on the way.
        cleaned: Vec<PathBuf>,
        /// Files that go byte for byte.
        files: Vec<PathBuf>,
        /// Files whose details cannot be removed: asked about first.
        ask: Vec<PathBuf>,
        /// Names to tell the user about: sent with their details, as they were asked for.
        unchanged: Vec<String>,
        /// Folders with no picture or video in them.
        folders: Vec<PathBuf>,
        /// Folders that have some: asked about first.
        ask_folders: Vec<(PathBuf, Folder)>,
    }

    /// Files that may say where they were taken, until the user says whether they go.
    pub(crate) struct Asking {
        conv: ConvId,
        files: Vec<PathBuf>,
        /// Set when what is asked about is one folder.
        folder: Option<Folder>,
    }

    /// What is asked about a folder with pictures or videos.
    #[derive(Debug)]
    pub(crate) struct Folder {
        /// Whether their location and device details are to be removed.
        pub(crate) remove: bool,
        /// One of them that cannot be cleaned, if there is one.
        pub(crate) cannot: Option<String>,
    }

    #[cfg(test)]
    impl Asking {
        pub(crate) fn files(&self) -> &[PathBuf] {
            &self.files
        }

        pub(crate) fn folder(&mut self) -> Option<&mut Folder> {
            self.folder.as_mut()
        }
    }

    pub(crate) struct Probe {
        conv: ConvId,
        /// What is being looked into.
        files: Vec<PathBuf>,
        rx: Receiver<Found>,
    }

    impl Probe {
        /// Its view closed: it is not finished.
        pub(crate) fn lost(self) -> crate::attach::parked::Held {
            crate::attach::parked::Held::Lost(self.conv, self.files)
        }
    }

    impl Asking {
        pub(crate) fn conv(&self) -> &ConvId {
            &self.conv
        }

        pub(crate) fn paths(&self) -> &[PathBuf] {
            &self.files
        }
    }

    /// The most entries of a folder looked at: more than the client zips.
    const MAX_ENTRIES: usize = 0x1_0000;

    /// What to ask about the folder at `root`: `None` when it holds no picture or video.
    /// Symbolic links are not followed, as they are not zipped.
    fn look_into_folder(root: &Path) -> Option<Folder> {
        let mut ask = Folder {
            remove: true,
            cannot: None,
        };
        let mut media = false;
        let mut dirs = vec![root.to_path_buf()];
        let mut seen = 0;
        while let Some(dir) = dirs.pop() {
            // What cannot be read here cannot be zipped either: the client says so.
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                seen += 1;
                if seen > MAX_ENTRIES {
                    return Some(ask);
                }
                let path = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => dirs.push(path),
                    Ok(kind) if kind.is_file() => {
                        if super::extension_in(&path, super::CANNOT) {
                            media = true;
                            ask.cannot
                                .get_or_insert_with(|| MediaSource::Path(path).name());
                        } else if super::extension_in(
                            &path,
                            zalor_video::scrub::CLEANABLE_EXTENSIONS,
                        ) {
                            media = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        media.then_some(ask)
    }

    /// One file message per folder; the client zips it. The size is unknown until then.
    fn folder_items(folders: Vec<PathBuf>) -> Vec<(MediaSource, u64)> {
        folders
            .into_iter()
            .map(|p| (MediaSource::Path(p), 0))
            .collect()
    }

    fn look_into(paths: Vec<PathBuf>, picked: Picked) -> Found {
        let mut found = Found::default();
        for path in paths {
            if path.is_dir() {
                match look_into_folder(&path) {
                    Some(ask) => found.ask_folders.push((path, ask)),
                    None => found.folders.push(path),
                }
                continue;
            }
            let name = MediaSource::Path(path.clone()).name();
            let video = pick::video_from_path(&path);
            let clean =
                !super::extension_in(&path, super::CANNOT) && zalor_video::scrub::can_clean(&path);
            match (video, clean) {
                (Some(_), true) if picked == Picked::Edit => found.edit.push(path),
                (Some(video), true) => found.videos.push(video),
                (video, _) if picked == Picked::Files => {
                    // Asked for as a file: it goes as one, unchanged.
                    if video.is_some() {
                        found.unchanged.push(name);
                    }
                    found.files.push(path);
                }
                (_, true) => found.cleaned.push(path),
                (_, false) => found.ask.push(path),
            }
        }
        found
    }

    impl AttachUi {
        /// Looks into `paths`, then sends them as [`Picked`] says ([`Self::poll_videos`]).
        pub(in crate::attach) fn send_videos_at(
            &mut self,
            _: &mut ModelCore,
            conv: &ConvId,
            paths: Vec<PathBuf>,
            picked: Picked,
        ) {
            if paths.is_empty() {
                return;
            }
            let (tx, rx) = mpsc::channel();
            let files = paths.clone();
            let spawned = std::thread::Builder::new()
                .name("zalor-video-probe".into())
                .spawn(move || {
                    let _ = tx.send(look_into(paths, picked));
                });
            match spawned {
                Ok(_) => self.probing.push(Probe {
                    conv: conv.clone(),
                    files,
                    rx,
                }),
                Err(e) => self.notice = Some(tf("video_edit.failed", &[("e", &e.to_string())])),
            }
        }

        /// Whether some picked file is still being looked into or asked about.
        pub(crate) fn holding_files(&self) -> bool {
            !self.probing.is_empty() || !self.asking.is_empty()
        }

        /// Asks about the first files whose details cannot be removed, or the first folder
        /// with pictures or videos.
        fn ask(&mut self, ctx: &Context, core: &mut ModelCore) {
            let Some(asking) = self.asking.first_mut() else {
                return;
            };
            let mut names = MediaSource::Path(asking.files[0].clone()).name();
            if asking.files.len() > 1 {
                let more = (asking.files.len() - 1).to_string();
                names = tf("attach.ask_more", &[("name", &names), ("n", &more)]);
            }
            let chat = core
                .state()
                .conversation(&asking.conv)
                .map_or_else(String::new, |c| c.name.clone());
            let (title, body) = if asking.folder.is_some() {
                ("attach.folder_title", "attach.folder_body")
            } else {
                ("attach.ask_title", "attach.ask_body")
            };
            let folder = &mut asking.folder;
            let screen = ctx.content_rect().size();
            let width = modal::fit_width(420.0, screen.x);
            let mut choice = None;
            let ((), closed) = modal::show_pinned(
                ctx,
                "zalor-send-with-details",
                t(title),
                width,
                true,
                |ui, _| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(pad::XL, 0))
                        .show(ui, |ui| {
                            ui.set_width((width - 32.0).max(64.0));
                            ui.add_space(space::M);
                            ui.label(tf(body, &[("name", &names), ("chat", &chat)]));
                            if let Some(folder) = folder {
                                ui.add_space(space::S);
                                let id = egui::Id::unique("zalor-folder-remove");
                                let label = t("attach.folder_remove");
                                if Checkbox::new(id, folder.remove, label)
                                    .show_row(ui, None)
                                    .clicked()
                                {
                                    folder.remove = !folder.remove;
                                }
                                if let Some(name) = folder.cannot.as_ref().filter(|_| folder.remove)
                                {
                                    ui.label(tf("attach.folder_cannot", &[("name", name)]));
                                }
                            }
                            ui.add_space(space::M);
                        });
                },
                |ui| choice = Footer::new(t("common.send")).show(ui),
            );
            match choice {
                Some(Choice::Confirm) => {
                    self.send_asked(core);
                    ctx.request_repaint();
                }
                Some(Choice::Cancel) => drop(self.asking.remove(0)),
                None if closed => drop(self.asking.remove(0)),
                None => {}
            }
        }

        /// Sends what the first question is about, as it was answered.
        pub(in crate::attach) fn send_asked(&mut self, core: &mut ModelCore) {
            if self.asking.is_empty() {
                return;
            }
            let asking = self.asking.remove(0);
            let now = time_fmt::now();
            let Some(folder) = &asking.folder else {
                for batch in asking.files.chunks(MAX_PER_SEND) {
                    let items = batch.iter().cloned().map(pick::file_from_path).collect();
                    let cmd = core.state_mut().send_files(&asking.conv, items, now);
                    core.dispatch_all(cmd);
                }
                return;
            };
            let items = folder_items(asking.files);
            let state = core.state_mut();
            // The videos' command is the one the client cleans for.
            let cmd = if folder.remove {
                state.send_video_files(&asking.conv, items, now)
            } else {
                state.send_files(&asking.conv, items, now)
            };
            core.dispatch_all(cmd);
        }

        /// Sends what has been looked into, in the order it was picked, and asks what has to
        /// be asked. Call every frame.
        pub(crate) fn poll_videos(&mut self, ctx: &Context, core: &mut ModelCore) {
            while let Some(probe) = self.probing.first() {
                let found = match probe.rx.try_recv() {
                    Ok(found) => found,
                    Err(TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(30));
                        break;
                    }
                    Err(TryRecvError::Disconnected) => Found::default(),
                };
                let conv = self.probing.remove(0).conv;
                self.send_found(core, &conv, found);
                ctx.request_repaint();
            }
            self.ask(ctx, core);
        }

        fn send_found(&mut self, core: &mut ModelCore, conv: &ConvId, found: Found) {
            let now = time_fmt::now();
            if !found.folders.is_empty() {
                let items = folder_items(found.folders);
                let cmd = core.state_mut().send_files(conv, items, now);
                core.dispatch_all(cmd);
            }
            if !found.videos.is_empty() {
                let cmd = core.state_mut().send_videos(conv, found.videos, now);
                core.dispatch_all(cmd);
            }
            if !found.cleaned.is_empty() {
                let items = found
                    .cleaned
                    .into_iter()
                    .map(pick::file_from_path)
                    .collect();
                let cmd = core.state_mut().send_video_files(conv, items, now);
                core.dispatch_all(cmd);
            }
            for batch in found.files.chunks(MAX_PER_SEND) {
                let items = batch.iter().cloned().map(pick::file_from_path).collect();
                let cmd = core.state_mut().send_files(conv, items, now);
                core.dispatch_all(cmd);
            }
            if !found.edit.is_empty() {
                self.video_edit = Some(VideoEdit::new(conv, found.edit));
            }
            if !found.ask.is_empty() {
                self.asking.push(Asking {
                    conv: conv.clone(),
                    files: found.ask,
                    folder: None,
                });
            }
            self.asking
                .extend(found.ask_folders.into_iter().map(|(path, ask)| Asking {
                    conv: conv.clone(),
                    files: vec![path],
                    folder: Some(ask),
                }));
            if let Some(name) = found.unchanged.first() {
                self.notice = Some(tf("attach.video_unchanged", &[("name", name)]));
            }
        }
    }
    #[cfg(test)]
    mod screen_tests {
        use super::*;
        use crate::responsive_tests::fits_a_finger;

        #[test]
        fn asking_about_the_details_fits() {
            let (model, _commands) = crate::test_support::chats();
            let mut core = model.lock();
            let mut attach = AttachUi::default();
            attach.asking.push(Asking {
                conv: ConvId::new("u:2"),
                files: vec![PathBuf::from("một-tên-video-rất-dài-để-xuống-dòng.mov")],
                folder: None,
            });
            fits_a_finger("zalor-send-with-details", |ui| {
                attach.ask(ui.ctx(), &mut core);
            });
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use zalor_model::{
        Account, AttachCommand, ClientEvent, Command, ConvId, Conversation, ConversationKind,
        UserId,
    };
    use zalor_video::testing::{TempClip, sample_clip};

    use super::Picked;
    use crate::attach::AttachUi;
    use crate::model::{ModelOptions, SharedModel};

    /// A clip that plays but whose details cannot be removed (its header claims a compressed
    /// part).
    fn uncleanable() -> TempClip {
        let mut clip = sample_clip(10, 10, 5, false);
        let moov = clip.windows(4).position(|w| w == b"moov").unwrap() - 4;
        let size = u32::from_be_bytes(clip[moov..moov + 4].try_into().unwrap());
        clip[moov..moov + 4].copy_from_slice(&(size + 8).to_be_bytes());
        clip.extend([0, 0, 0, 8, b'c', b'm', b'o', b'v']);
        TempClip::new(&clip)
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        ctx
    }

    /// The paths of the videos' command, and of the files', among what was sent.
    fn commands(rx: &mpsc::Receiver<Command>) -> [Vec<PathBuf>; 2] {
        let mut sent = [Vec::new(), Vec::new()];
        for command in rx.try_iter() {
            let (into, items) = match command {
                Command::Attach(AttachCommand::SendVideos { items, .. }) => (0, items),
                Command::Attach(AttachCommand::SendFiles { items, .. }) => (1, items),
                _ => continue,
            };
            sent[into].extend(items.into_iter().filter_map(|i| match i.source {
                zalor_model::MediaSource::Path(p) => Some(p),
                zalor_model::MediaSource::Bytes { .. } => None,
            }));
        }
        sent
    }

    /// Picks `paths` and waits for them to be looked into.
    fn picked(
        paths: Vec<PathBuf>,
        how: Picked,
    ) -> (AttachUi, SharedModel, mpsc::Receiver<Command>) {
        let (tx, rx) = mpsc::channel();
        let model = SharedModel::new(
            Box::new(tx),
            &ModelOptions {
                auto_start_login: false,
                ..ModelOptions::default()
            },
        );
        let mut core = model.lock();
        let conv = ConvId::new("u:1");
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            avatar_url: None,
            phone: None,
        }));
        core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Lan",
        )]));
        let mut ui = AttachUi::default();
        ui.send_videos_at(&mut core, &conv, paths, how);
        let ctx = context();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ui.probing.is_empty() && Instant::now() < deadline {
            let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
                ui.poll_videos(&ctx, &mut core);
            });
            out.textures_delta.clear();
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(core);
        (ui, model, rx)
    }

    /// Picks `paths` and returns what was sent.
    fn send_paths(paths: Vec<PathBuf>, how: Picked) -> (AttachUi, [Vec<PathBuf>; 2]) {
        let (ui, _, rx) = picked(paths, how);
        (ui, commands(&rx))
    }

    fn send(files: &[&TempClip], how: Picked) -> (AttachUi, [Vec<PathBuf>; 2]) {
        send_paths(files.iter().map(|f| f.path().to_path_buf()).collect(), how)
    }

    #[test]
    fn what_cannot_be_cleaned_is_asked_about_unless_attached_as_a_file() {
        let good = TempClip::new(&sample_clip(10, 10, 5, false));
        let bad = uncleanable();
        let (ui, sent) = send(&[&good, &bad], Picked::Media);
        assert_eq!(sent, [vec![good.path().to_path_buf()], vec![]]);
        assert!(ui.holding_files(), "nothing goes before the answer");
        assert_eq!(ui.asking[0].files(), [bad.path().to_path_buf()]);
        let (ui, sent) = send(&[&good, &bad], Picked::Files);
        assert_eq!(
            sent,
            [
                vec![good.path().to_path_buf()],
                vec![bad.path().to_path_buf()]
            ]
        );
        assert!(ui.asking.is_empty() && ui.notice.is_some());
        // With the editor, only what can be cleaned opens in it.
        let (ui, sent) = send(&[&good, &bad], Picked::Edit);
        assert!(sent.iter().all(Vec::is_empty));
        assert!(ui.video_edit.is_some() && ui.holding_files());
    }

    #[test]
    fn a_folder_with_pictures_is_asked_about_and_one_without_goes() {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str, files: &[&str]| {
            let root = dir.path().join(name);
            std::fs::create_dir_all(root.join("sub")).unwrap();
            for file in files {
                std::fs::write(root.join("sub").join(file), "x").unwrap();
            }
            root
        };
        let papers = folder("papers", &["a.pdf"]);
        let trip = folder("trip", &["a.jpg", "b.mkv"]);
        let (ui, sent) = send_paths(vec![papers.clone(), trip.clone()], Picked::Media);
        assert_eq!(sent, [vec![], vec![papers]]);
        assert_eq!(ui.asking[0].files(), [trip]);
        let ask = ui.asking.into_iter().next().unwrap().folder().map(|f| {
            assert!(f.remove, "on unless unticked");
            f.cannot.clone()
        });
        assert_eq!(ask, Some(Some("b.mkv".to_owned())));
    }

    /// The answer decides which command goes: the videos' one is cleaned by the client.
    #[test]
    fn the_answer_about_a_folder_decides_whether_it_is_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("trip");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.jpg"), "x").unwrap();
        for (remove, into) in [(true, 0), (false, 1)] {
            let (mut ui, model, rx) = picked(vec![root.clone()], Picked::Media);
            let mut core = model.lock();
            ui.asking[0].folder().unwrap().remove = remove;
            ui.send_asked(&mut core);
            assert!(!ui.holding_files());
            let sent = commands(&rx);
            assert_eq!(sent[into], vec![root.clone()], "{remove}");
            assert!(sent[1 - into].is_empty(), "{remove}");
        }
    }

    #[test]
    fn pictures_that_are_not_re_encoded_are_looked_into() {
        use std::path::Path;
        for name in ["a.HEIC", "a.jxl", "a.3gp", "a.mkv", "a.dng", "a.mov"] {
            assert!(super::needs_a_look(Path::new(name)), "{name}");
        }
        for name in ["a.pdf", "a.zip", "a.jpg", "a.ts"] {
            assert!(!super::needs_a_look(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn a_video_that_cannot_play_here_is_still_cleaned_unless_attached_as_a_file() {
        // No H.264 track: a header the client can clean, and nothing the player can show.
        let mut clip = sample_clip(10, 10, 5, false);
        // The sample entry in `stsd` says it is HEVC.
        let stsd = clip.windows(4).position(|w| w == b"stsd").unwrap();
        clip[stsd + 16..stsd + 20].copy_from_slice(b"hvc1");
        let other = TempClip::new(&clip);
        let (_, sent) = send(&[&other], Picked::Media);
        assert_eq!(sent, [vec![other.path().to_path_buf()], vec![]]);
        let (ui, sent) = send(&[&other], Picked::Files);
        assert_eq!(sent, [vec![], vec![other.path().to_path_buf()]]);
        assert!(ui.notice.is_none() && ui.asking.is_empty());
    }
}
