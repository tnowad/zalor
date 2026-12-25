//! Fetching media, videos and files.
//!
//! Media the server no longer has: Zalo keeps files for a while only, and a download that
//! answers 404 or 410 makes the message show as unavailable instead of failing again and again.

use super::State;
use super::{Media, VideoLoad};
use crate::event::{ClientEvent, Command};
use crate::system_line::{encode, token};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The most bytes of fetched pictures, voice messages and cards waiting in the model to be
/// decoded.
const MAX_HELD_BYTES: usize = 96 * 1024 * 1024;

static HELD_LIMIT: AtomicUsize = AtomicUsize::new(MAX_HELD_BYTES);

/// Lowers [`MAX_HELD_BYTES`] on a device with little memory.
pub fn limit_held_media(bytes: usize) {
    HELD_LIMIT.store(bytes.min(MAX_HELD_BYTES), Ordering::Relaxed);
}

impl State {
    /// Where the picture at `url` is: `None` if nobody asked for it (or its bytes were taken).
    pub fn media(&self, url: &str) -> Option<&Media> {
        self.media.get(url)
    }

    /// Asks for the picture at `url` unless it was asked for already. Returns the command that
    /// fetches it. `None` when signed out, the URL is empty or it is pending, loaded or failed.
    pub fn request_media(&mut self, url: &str) -> Option<Command> {
        if url.is_empty() || self.account().is_none() || self.media.contains_key(url) {
            return None;
        }
        self.media.insert(url.to_owned(), Media::Pending);
        Some(Command::FetchMedia {
            url: url.to_owned(),
        })
    }

    /// Forgets that fetching `url` failed, so that the next [`Self::request_media`] tries
    /// again.
    pub fn retry_media(&mut self, url: &str) {
        if !self.moved.contains_key(url) && matches!(self.media.get(url), Some(Media::Failed)) {
            self.media.remove(url);
        }
    }

    /// The Zalo addresses whose download was sent on to another host, with that host.
    pub fn moved(&self) -> &std::collections::HashMap<String, String> {
        &self.moved
    }

    /// The user's press on an address that moved: allows it, and starts again what failed. A
    /// picture or voice message is then asked for as usual; the commands go first.
    pub fn follow_redirect(&mut self, url: &str) -> Vec<Command> {
        if self.moved.remove(url).is_none() {
            return Vec::new();
        }
        self.retry_media(url);
        let mut commands = vec![Command::FollowRedirect {
            url: url.to_owned(),
        }];
        if matches!(self.videos.get(url), Some(VideoLoad::Failed(_))) {
            commands.extend(self.request_video(url));
        }
        commands
    }

    /// Keeps what was downloaded and not yet taken within [`MAX_HELD_BYTES`]: pictures
    /// scrolled away before they arrived are never taken. What goes is asked for again if it
    /// is ever wanted (the client has it on disk). `newest` stays.
    fn bound_held(&mut self, newest: &str) {
        let size = |m: &Media| match m {
            Media::Loaded(bytes) => bytes.len(),
            Media::Pending | Media::Failed => 0,
        };
        let mut held: usize = self.media.values().map(size).sum();
        let limit = HELD_LIMIT.load(Ordering::Relaxed);
        if held <= limit {
            return;
        }
        self.media.retain(|url, m| {
            let n = size(m);
            let drop = held > limit && n > 0 && url != newest;
            if drop {
                held -= n;
            }
            !drop
        });
    }

    /// Takes the loaded bytes of `url` out of the model (the UI keeps the decoded picture). A
    /// later [`Self::request_media`] fetches it again.
    pub fn take_media(&mut self, url: &str) -> Option<Arc<[u8]>> {
        match self.media.get(url) {
            Some(Media::Loaded(_)) => match self.media.remove(url) {
                Some(Media::Loaded(bytes)) => Some(bytes),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether a download of `url` ([`Self::open_file`], [`Self::save_file`]) is running.
    pub fn is_downloading(&self, url: &str) -> bool {
        self.downloads.contains(url)
    }

    /// Where the download of `url` finished, if one did this session.
    pub fn downloaded_path(&self, url: &str) -> Option<&str> {
        self.downloaded.get(url).map(String::as_str)
    }

    /// Opens the file at `url` with the system's default app (after downloading it). `None`
    /// when signed out, the URL is empty or a download of it is running.
    pub fn open_file(&mut self, url: &str, name: &str) -> Option<Command> {
        self.start_download(url).then(|| Command::OpenFile {
            url: url.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Saves the file at `url` into the downloads folder. `None` as for [`Self::open_file`].
    pub fn save_file(&mut self, url: &str, name: &str) -> Option<Command> {
        self.start_download(url).then(|| Command::SaveFile {
            url: url.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Downloads the file at `url` for keeping ([`Command::KeepFile`]). `None` when signed
    /// out, the URL is empty or it is on this device already.
    pub fn keep_file(&mut self, url: &str, name: &str) -> Option<Command> {
        if url.is_empty() || self.account().is_none() || self.downloaded.contains_key(url) {
            return None;
        }
        self.keep_failed.remove(url);
        Some(Command::KeepFile {
            url: url.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Whether [`Self::keep_file`] of `url` has ended, and with the file.
    pub fn kept(&self, url: &str) -> Option<bool> {
        if self.downloaded.contains_key(url) {
            Some(true)
        } else {
            self.keep_failed.contains(url).then_some(false)
        }
    }

    pub(in crate::state) fn file_kept(&mut self, url: String, path: Option<String>) {
        self.transfers.remove(&url);
        match path {
            Some(path) => {
                self.downloaded.insert(url, path);
            }
            None => {
                self.keep_failed.insert(url);
            }
        }
    }

    /// Where the video at `url` is for the in-app player, if it was asked for.
    pub fn video(&self, url: &str) -> Option<&VideoLoad> {
        self.videos.get(url)
    }

    /// Asks for the video at `url` (to a temporary file). `None` when signed out, the URL is
    /// empty or it is downloading or ready already; a failed one is asked for again.
    pub fn request_video(&mut self, url: &str) -> Option<Command> {
        if url.is_empty()
            || self.account().is_none()
            || self.moved.contains_key(url)
            || matches!(
                self.videos.get(url),
                Some(VideoLoad::Downloading { .. } | VideoLoad::Ready(_))
            )
        {
            return None;
        }
        self.videos.insert(
            url.to_owned(),
            VideoLoad::Downloading {
                done: 0,
                total: None,
            },
        );
        Some(Command::FetchVideo {
            url: url.to_owned(),
        })
    }

    /// Forgets the video at `url` and returns the path of its temporary file, if it was ready:
    /// the UI deletes the file when the player closes.
    pub fn forget_video(&mut self, url: &str) -> Option<String> {
        match self.videos.remove(url) {
            Some(VideoLoad::Ready(path)) => Some(path),
            _ => None,
        }
    }

    /// [`ClientEvent::VideoProgress`], [`ClientEvent::VideoReady`] and
    /// [`ClientEvent::VideoFailed`]. Answers for videos nobody waits for (any more) are dropped.
    pub(in crate::state) fn apply_video(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::VideoProgress { url, done, total } => {
                if let Some(slot @ VideoLoad::Downloading { .. }) = self.videos.get_mut(&url) {
                    *slot = VideoLoad::Downloading { done, total };
                }
            }
            ClientEvent::VideoReady { url, path } => {
                if let Some(slot) = self.videos.get_mut(&url) {
                    *slot = VideoLoad::Ready(path);
                }
            }
            ClientEvent::VideoFailed { url, reason } => {
                self.note_gone(&url, &reason);
                if let Some(slot) = self.videos.get_mut(&url) {
                    *slot = VideoLoad::Failed(reason);
                }
            }
            _ => {}
        }
    }

    pub(in crate::state) fn start_download(&mut self, url: &str) -> bool {
        let start =
            !url.is_empty() && self.account().is_some() && self.downloads.insert(url.to_owned());
        if start {
            self.cancelled.remove(url);
        }
        start
    }

    /// [`ClientEvent::FileDownloaded`] and [`ClientEvent::FileFailed`].
    pub(in crate::state) fn apply_download(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::FileDownloaded { url, path, opened } => {
                self.downloads.remove(&url);
                self.transfers.remove(&url);
                self.downloaded.insert(url, path.clone());
                if !opened {
                    self.info = Some(encode(
                        &format!("Saved to {path}"),
                        "info.saved_to",
                        &[("path", &path)],
                    ));
                }
            }
            ClientEvent::FilesOnDevice { files } => self.downloaded.extend(files),
            ClientEvent::FileFailed { url, reason } => {
                self.note_gone(&url, &reason);
                self.downloads.remove(&url);
                self.transfers.remove(&url);
                // The wording [`is_gone`] matches is the app's own, so it has a phrase.
                let why = if reason == GONE_FILE {
                    token("err.file_gone")
                } else {
                    reason.clone()
                };
                self.last_error = Some(encode(
                    &format!("Download failed: {reason}"),
                    "err.download_failed",
                    &[("e", &why)],
                ));
            }
            _ => {}
        }
    }

    /// The media events of [`Self::apply`]. Answers nobody asked for (any more) are dropped.
    pub(in crate::state) fn apply_media(&mut self, event: ClientEvent) {
        let (url, media) = match event {
            ClientEvent::MediaLoaded { url, bytes } => (url, Media::Loaded(bytes.into())),
            ClientEvent::MediaFailed { url, reason } => {
                self.note_gone(&url, &reason);
                (url, Media::Failed)
            }
            event => return self.apply_download(event),
        };
        self.transfers.remove(&url);
        if let Some(slot) = self.media.get_mut(&url) {
            *slot = media;
            self.bound_held(&url);
        }
    }
}

/// What the app says when a file has left the server.
const GONE_FILE: &str = "the file is no longer on Zalo's server";

/// Whether the failure `reason` of a fetch says the server no longer has the content (the HTTP
/// statuses 404 and 410, or the app's wording for them).
pub fn is_gone(reason: &str) -> bool {
    ["HTTP 404", "HTTP 410", "no longer on Zalo's server"]
        .iter()
        .any(|m| reason.contains(m))
}

impl State {
    /// Notes that a fetch of `url` failed with `reason`.
    pub(in crate::state) fn note_gone(&mut self, url: &str, reason: &str) {
        if is_gone(reason) {
            self.expired.insert(url.to_owned());
        }
    }

    /// Whether `url` turned out to be gone from the server.
    pub fn is_expired(&self, url: &str) -> bool {
        self.expired.contains(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::ClientEvent;

    /// Pictures that arrive and are never drawn are not all kept.
    #[test]
    fn bytes_nobody_takes_are_bounded() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(crate::Account {
            user_id: crate::UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let size = MAX_HELD_BYTES / 4;
        for i in 0..10 {
            let url = i.to_string();
            assert!(s.request_media(&url).is_some());
            s.apply(ClientEvent::MediaLoaded {
                url,
                bytes: vec![0; size],
            });
        }
        let held = (0..10)
            .filter(|i| s.media(&i.to_string()).is_some())
            .count();
        assert_eq!(held, 4);
        assert!(s.media("9").is_some(), "the newest stays");
    }

    #[test]
    fn only_a_gone_answer_marks_a_url() {
        let mut s = State::default();
        for (url, reason) in [("a", "HTTP 404"), ("b", "HTTP 500"), ("c", "timed out")] {
            s.apply(ClientEvent::MediaFailed {
                url: url.into(),
                reason: reason.into(),
            });
        }
        s.apply(ClientEvent::FileFailed {
            url: "f".into(),
            reason: "the file is no longer on Zalo's server".into(),
        });
        assert!(s.is_expired("a") && s.is_expired("f"));
        assert!(!s.is_expired("b") && !s.is_expired("c"));
    }

    #[test]
    fn a_file_kept_for_an_export_ends_either_way() {
        let mut s = State::default();
        assert!(s.keep_file("u", "a.pdf").is_none(), "signed out");
        s.apply(ClientEvent::LoggedIn(crate::Account {
            user_id: crate::UserId::new("1"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(matches!(
            s.keep_file("u", "a.pdf"),
            Some(Command::KeepFile { .. })
        ));
        assert_eq!(s.kept("u"), None);
        let kept = |path: Option<&str>| ClientEvent::FileKept {
            url: "u".into(),
            path: path.map(Into::into),
        };
        s.apply(kept(None));
        assert_eq!(s.kept("u"), Some(false));
        // Asked again after a failure.
        assert!(s.keep_file("u", "a.pdf").is_some());
        assert_eq!(s.kept("u"), None);
        s.apply(kept(Some("/tmp/a.pdf")));
        assert_eq!(s.kept("u"), Some(true));
        assert!(s.keep_file("u", "a.pdf").is_none());
    }
}

#[cfg(test)]
mod moved_tests {
    use super::*;
    use crate::{Account, UserId};

    /// A download sent on to another site is not asked for again until the user presses, and
    /// then the allowance goes out before the fetch.
    #[test]
    fn a_moved_address_waits_for_a_press() {
        let url = "https://f.zadn.vn/a.jpg";
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(s.request_media(url).is_some());
        assert!(s.request_video(url).is_some());
        for event in [
            ClientEvent::MediaMoved {
                url: url.into(),
                host: "other.test".into(),
            },
            ClientEvent::MediaFailed {
                url: url.into(),
                reason: String::new(),
            },
            ClientEvent::VideoFailed {
                url: url.into(),
                reason: String::new(),
            },
        ] {
            s.apply(event);
        }
        s.retry_media(url);
        assert!(s.request_media(url).is_none());
        assert!(s.request_video(url).is_none());
        let commands = s.follow_redirect(url);
        assert!(matches!(
            commands.as_slice(),
            [Command::FollowRedirect { .. }, Command::FetchVideo { .. }]
        ));
        assert!(s.request_media(url).is_some());
        assert!(s.follow_redirect(url).is_empty());
    }
}
