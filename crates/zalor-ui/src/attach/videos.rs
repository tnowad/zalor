//! Videos, and pictures that are not re-encoded, are looked into before they go, on a thread of
//! their own: whether a video can go as a video message, and whether the location and device
//! details can be removed ([`zalor_video::scrub`]; the client removes them). Where they cannot,
//! the user is asked before anything is sent. What is attached with "Attach a file" goes byte for
//! byte.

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
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::time::Duration;

    use egui::Context;
    use zalor_model::{ConvId, MediaSource, PickedVideo};

    use super::Picked;
    use crate::attach::AttachUi;
    use crate::attach::pick::{self, MAX_PER_SEND};
    use crate::attach::video_edit::VideoEdit;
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
    }

    /// Files that may say where they were taken, until the user says whether they go.
    pub(crate) struct Asking {
        conv: ConvId,
        files: Vec<PathBuf>,
    }

    #[cfg(test)]
    impl Asking {
        pub(crate) fn files(&self) -> &[PathBuf] {
            &self.files
        }
    }

    pub(crate) struct Probe {
        conv: ConvId,
        rx: Receiver<Found>,
    }

    fn look_into(paths: Vec<PathBuf>, picked: Picked) -> Found {
        let mut found = Found::default();
        for path in paths {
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
            let spawned = std::thread::Builder::new()
                .name("zalor-video-probe".into())
                .spawn(move || {
                    let _ = tx.send(look_into(paths, picked));
                });
            match spawned {
                Ok(_) => self.probing.push(Probe {
                    conv: conv.clone(),
                    rx,
                }),
                Err(e) => self.notice = Some(tf("video_edit.failed", &[("e", &e.to_string())])),
            }
        }

        /// Whether some picked file is still being looked into or asked about.
        pub(crate) fn holding_files(&self) -> bool {
            !self.probing.is_empty() || !self.asking.is_empty()
        }

        /// Asks about the first files whose details cannot be removed.
        fn ask(&mut self, ctx: &Context, core: &mut ModelCore) {
            let Some(asking) = self.asking.first() else {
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
            let screen = ctx.content_rect().size();
            let width = modal::fit_width(420.0, screen.x);
            let mut choice = None;
            let ((), closed) = modal::show_pinned(
                ctx,
                "zalor-send-with-details",
                t("attach.ask_title"),
                width,
                true,
                |ui, _| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(pad::XL, 0))
                        .show(ui, |ui| {
                            ui.set_width((width - 32.0).max(64.0));
                            ui.add_space(space::M);
                            ui.label(tf("attach.ask_body", &[("name", &names), ("chat", &chat)]));
                            ui.add_space(space::M);
                        });
                },
                |ui| choice = Footer::new(t("common.send")).show(ui),
            );
            match choice {
                Some(Choice::Confirm) => {
                    let asking = self.asking.remove(0);
                    for batch in asking.files.chunks(MAX_PER_SEND) {
                        let items = batch.iter().cloned().map(pick::file_from_path).collect();
                        let cmd = core
                            .state_mut()
                            .send_files(&asking.conv, items, time_fmt::now());
                        core.dispatch_all(cmd);
                    }
                    ctx.request_repaint();
                }
                Some(Choice::Cancel) => drop(self.asking.remove(0)),
                None if closed => drop(self.asking.remove(0)),
                None => {}
            }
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
                });
            }
            if let Some(name) = found.unchanged.first() {
                self.notice = Some(tf("attach.video_unchanged", &[("name", name)]));
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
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

    /// Picks `files` and returns what was sent: the paths of the videos' command, and of the
    /// files'.
    fn send(files: &[&TempClip], picked: Picked) -> (AttachUi, [Vec<std::path::PathBuf>; 2]) {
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
        let paths = files.iter().map(|f| f.path().to_path_buf()).collect();
        ui.send_videos_at(&mut core, &conv, paths, picked);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ui.probing.is_empty() && Instant::now() < deadline {
            let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
                ui.poll_videos(&ctx, &mut core);
            });
            out.textures_delta.clear();
            std::thread::sleep(Duration::from_millis(2));
        }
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
        (ui, sent)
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
