//! Videos on their way out are looked into first, on a thread of their own: whether they can go
//! as a video message, and whether their location and device details can be removed
//! ([`zalor_video::scrub`]; the client removes them). A video sent as a file from "Attach a
//! file" goes byte for byte.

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

/// Whether `path` is looked into before it is sent. There is no player on the web: a video is
/// a file there.
pub(super) fn is_video_to_look_into(path: &Path) -> bool {
    cfg!(not(target_arch = "wasm32")) && super::pick::is_video_name(path)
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
    pub(crate) fn looking_into_videos(&self) -> bool {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use native::Probe;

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
    use crate::i18n::tf;
    use crate::model::ModelCore;
    use crate::time_fmt;

    /// What each of the picked videos turned out to be.
    #[derive(Default)]
    struct Found {
        /// Video messages.
        videos: Vec<PickedVideo>,
        /// Video messages once they have been through the editor.
        edit: Vec<PathBuf>,
        /// Files that are cleaned on the way.
        cleaned: Vec<PathBuf>,
        /// Files that go byte for byte.
        files: Vec<PathBuf>,
        /// Names to tell the user about: not sent, or sent with their details.
        refused: Vec<String>,
        unchanged: Vec<String>,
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
            let clean = zalor_video::scrub::can_clean(&path);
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
                (_, false) => found.refused.push(name),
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

        /// Whether some video is still being looked into.
        pub(crate) fn looking_into_videos(&self) -> bool {
            !self.probing.is_empty()
        }

        /// Sends what has been looked into, in the order it was picked.
        pub(crate) fn poll_videos(&mut self, ctx: &Context, core: &mut ModelCore) {
            while let Some(probe) = self.probing.first() {
                let found = match probe.rx.try_recv() {
                    Ok(found) => found,
                    Err(TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(30));
                        return;
                    }
                    Err(TryRecvError::Disconnected) => Found::default(),
                };
                let conv = self.probing.remove(0).conv;
                self.send_found(core, &conv, found);
                ctx.request_repaint();
            }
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
            if let Some(name) = found.refused.first() {
                self.notice = Some(tf("attach.video_unclean", &[("name", name)]));
            } else if let Some(name) = found.unchanged.first() {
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
        let deadline = Instant::now() + Duration::from_secs(10);
        while ui.looking_into_videos() && Instant::now() < deadline {
            ui.poll_videos(&ctx, &mut core);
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
    fn a_video_whose_details_cannot_be_removed_is_only_sent_as_an_attached_file() {
        let good = TempClip::new(&sample_clip(10, 10, 5, false));
        let bad = uncleanable();
        let (ui, sent) = send(&[&good, &bad], Picked::Media);
        assert_eq!(sent, [vec![good.path().to_path_buf()], vec![]]);
        assert!(ui.notice.as_ref().is_some_and(|n| n.contains(".mp4")));
        let (ui, sent) = send(&[&good, &bad], Picked::Files);
        assert_eq!(
            sent,
            [
                vec![good.path().to_path_buf()],
                vec![bad.path().to_path_buf()]
            ]
        );
        assert!(ui.notice.is_some(), "said that it goes unchanged");
        // With the editor, only what can be cleaned opens in it.
        let (ui, sent) = send(&[&good, &bad], Picked::Edit);
        assert!(sent.iter().all(Vec::is_empty));
        assert!(ui.video_edit.is_some() && ui.notice.is_some());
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
        assert!(ui.notice.is_none());
    }
}
