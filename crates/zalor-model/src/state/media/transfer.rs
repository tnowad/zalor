//! Download progress and cancel for chat media (`crate::transfer`): the files of
//! [`State::open_file`] / [`State::save_file`], the pictures and voice messages of
//! [`State::request_media`] and the videos of [`State::request_video`].
//!
//! Zalo PC shows a percent and the bytes received on a file card and lets the user cancel the
//! download; it has no pause for a chat file (pause and resume exist only for the zCloud group
//! download), so there is none here either (`docs/re/media-viewer-downloads.md`).

use super::{State, VideoLoad};
use crate::event::{ClientEvent, Command};
use crate::transfer::Transfer;

impl State {
    /// How far the download of `url` has got: a file, a picture, a voice message or a video.
    /// `None` when nothing is downloading it or the first progress has not arrived yet.
    pub fn transfer(&self, url: &str) -> Option<Transfer> {
        if let Some(VideoLoad::Downloading { done, total }) = self.videos.get(url) {
            return Some(Transfer::new(*done, *total));
        }
        self.transfers.get(url).copied()
    }

    /// Whether `url` is being downloaded in any way (file, picture or voice, video).
    pub fn is_transferring(&self, url: &str) -> bool {
        self.downloads.contains(url)
            || matches!(self.videos.get(url), Some(VideoLoad::Downloading { .. }))
            || matches!(self.media.get(url), Some(super::Media::Pending))
    }

    /// Whether the user cancelled the last download of `url` (the card says "Cancelled" until it
    /// is started again).
    pub fn download_cancelled(&self, url: &str) -> bool {
        self.cancelled.contains(url)
    }

    /// The files being downloaded, each with how far it has got once known.
    pub fn file_downloads(&self) -> impl Iterator<Item = (&str, Option<Transfer>)> {
        self.downloads
            .iter()
            .map(|url| (url.as_str(), self.transfers.get(url).copied()))
    }

    /// Cancels the file download or video fetch of `url`. `None` when it is not running (a
    /// picture or voice message in flight is not cancellable: the PC offers no cancel for them).
    pub fn cancel_download(&mut self, url: &str) -> Option<Command> {
        let file = self.downloads.remove(url);
        let video = matches!(self.videos.get(url), Some(VideoLoad::Downloading { .. }));
        if video {
            self.videos.remove(url);
        }
        if !(file || video) {
            return None;
        }
        self.transfers.remove(url);
        self.cancelled.insert(url.to_owned());
        Some(Command::CancelDownload {
            url: url.to_owned(),
        })
    }

    /// [`ClientEvent::FileProgress`], [`ClientEvent::MediaProgress`] and
    /// [`ClientEvent::FileCancelled`]. Progress for a download nobody waits for is dropped.
    pub(in crate::state) fn apply_transfer(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::FileProgress { url, done, total } => {
                // The player may be waiting for a download of its video that already runs.
                if let Some(slot @ VideoLoad::Downloading { .. }) = self.videos.get_mut(&url) {
                    *slot = VideoLoad::Downloading { done, total };
                }
                if self.downloads.contains(&url) {
                    self.transfers.insert(url, Transfer::new(done, total));
                }
            }
            ClientEvent::MediaProgress { url, done, total } => {
                if matches!(self.media.get(&url), Some(super::Media::Pending)) {
                    self.transfers.insert(url, Transfer::new(done, total));
                }
            }
            ClientEvent::FileCancelled { url } => {
                self.downloads.remove(&url);
                self.transfers.remove(&url);
                self.cancelled.insert(url);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Account;
    use crate::ids::UserId;

    fn signed_in() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        s
    }

    #[test]
    fn a_file_download_reports_bytes_and_ends_clean() {
        let mut s = signed_in();
        let url = "https://f.test/a.pdf";
        assert!(s.save_file(url, "a.pdf").is_some());
        assert!(s.is_transferring(url));
        assert_eq!(s.transfer(url), None, "no progress yet");
        s.apply(ClientEvent::FileProgress {
            url: url.into(),
            done: 250,
            total: Some(1000),
        });
        let t = s.transfer(url).unwrap();
        assert_eq!((t.done, t.percent()), (250, Some(25)));
        s.apply(ClientEvent::FileDownloaded {
            url: url.into(),
            path: "/d/a.pdf".into(),
            opened: false,
        });
        assert_eq!(s.transfer(url), None);
        assert!(!s.is_transferring(url));
        // Late progress after the end changes nothing.
        s.apply(ClientEvent::FileProgress {
            url: url.into(),
            done: 900,
            total: Some(1000),
        });
        assert_eq!(s.transfer(url), None);
    }

    #[test]
    fn cancel_stops_a_file_and_marks_it_until_started_again() {
        let mut s = signed_in();
        let url = "https://f.test/b.zip";
        assert_eq!(s.cancel_download(url), None, "nothing runs");
        s.save_file(url, "b.zip");
        s.apply(ClientEvent::FileProgress {
            url: url.into(),
            done: 1,
            total: None,
        });
        assert_eq!(
            s.cancel_download(url),
            Some(Command::CancelDownload { url: url.into() })
        );
        assert!(!s.is_downloading(url));
        assert_eq!(s.transfer(url), None);
        assert!(s.download_cancelled(url));
        assert_eq!(s.cancel_download(url), None, "already cancelled");
        // The backend's confirmation is harmless and raises no error.
        s.apply(ClientEvent::FileCancelled { url: url.into() });
        assert_eq!(s.last_error(), None);
        // Starting it again clears the mark.
        assert!(s.save_file(url, "b.zip").is_some());
        assert!(!s.download_cancelled(url));
    }

    #[test]
    fn a_video_fetch_cancels_too_and_picture_progress_is_read_only() {
        let mut s = signed_in();
        let video = "https://v.test/v.mp4";
        s.request_video(video);
        s.apply(ClientEvent::VideoProgress {
            url: video.into(),
            done: 5,
            total: Some(10),
        });
        assert_eq!(s.transfer(video).unwrap().percent(), Some(50));
        assert!(s.cancel_download(video).is_some());
        assert_eq!(s.video(video), None);

        let pic = "https://p.test/p.jpg";
        s.apply(ClientEvent::MediaProgress {
            url: pic.into(),
            done: 1,
            total: Some(2),
        });
        assert_eq!(s.transfer(pic), None, "nobody asked for it");
        s.request_media(pic);
        s.apply(ClientEvent::MediaProgress {
            url: pic.into(),
            done: 1,
            total: Some(2),
        });
        assert_eq!(s.transfer(pic).unwrap().percent(), Some(50));
        assert!(s.is_transferring(pic));
        assert_eq!(s.cancel_download(pic), None, "pictures have no cancel");
        s.apply(ClientEvent::MediaLoaded {
            url: pic.into(),
            bytes: vec![1],
        });
        assert_eq!(s.transfer(pic), None);
    }

    /// The player waiting for an auto-download of the video hears its `FileProgress`.
    #[test]
    fn a_video_waiting_for_a_running_download_shows_its_progress() {
        let mut s = signed_in();
        let url = "https://f.test/a.mp4";
        assert!(s.request_video(url).is_some());
        s.apply(ClientEvent::FileProgress {
            url: url.into(),
            done: 5,
            total: Some(10),
        });
        assert_eq!(s.transfer(url), Some(Transfer::new(5, Some(10))));
        assert_eq!(
            s.video(url),
            Some(&VideoLoad::Downloading {
                done: 5,
                total: Some(10)
            })
        );
    }
}
