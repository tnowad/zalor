//! The attachment intents and events of [`State`] (`crate::attach`).

use std::sync::Arc;

use super::State;
use crate::attach::{AttachCommand, AttachEvent, BankCard, MediaSource, OutgoingItem, Upload};
use crate::content::ContactCard;
use crate::domain::{Attachment, AttachmentKind, MessageBody};
use crate::event::{ClientEvent, Command};
use crate::ids::{ConvId, LocalId, Timestamp, UserId};

/// A photo picked for sending: where it is, its size in bytes and, when known, its pixel size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedPhoto {
    pub source: MediaSource,
    pub size: u64,
    pub dimensions: Option<(u32, u32)>,
}

/// A video picked for sending as a video message: where it is, its size in bytes and what the
/// file's header says (picture size, length).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedVideo {
    pub source: MediaSource,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
}

const LOCAL_VOICE: &str = "zalor-local:voice/";

/// The media key of a pending voice message's own audio (never fetched from the network).
pub fn local_voice_url(local_id: LocalId) -> String {
    format!("{LOCAL_VOICE}{local_id}")
}

/// The message a [`local_voice_url`] stands for; `None` for any other URL.
pub fn local_voice_id(url: &str) -> Option<LocalId> {
    url.strip_prefix(LOCAL_VOICE)?.parse().ok().map(LocalId)
}

impl State {
    /// Uploads in flight for `conv`, oldest first (the composer's progress chips).
    pub fn uploads(&self, conv: &ConvId) -> impl Iterator<Item = &Upload> {
        let conv = conv.clone();
        self.uploads.values().filter(move |u| u.conv == conv)
    }

    /// Every upload in flight, whatever its chat (a phone's progress notification).
    pub fn all_uploads(&self) -> impl Iterator<Item = &Upload> {
        self.uploads.values()
    }

    /// The bank list, once loaded ([`AttachCommand::LoadBanks`]).
    pub fn banks(&self) -> &[crate::attach::Bank] {
        &self.banks
    }

    /// Asks for the bank list unless it is loaded.
    pub fn load_banks(&self) -> Option<Command> {
        self.banks
            .is_empty()
            .then_some(Command::Attach(AttachCommand::LoadBanks))
    }

    /// Sends `photos` to `conv` (an album when there are two or more). Adds one pending image
    /// message and one upload chip per photo. `None` when signed out, `conv` is unknown or
    /// nothing was picked.
    pub fn send_photos(
        &mut self,
        conv: &ConvId,
        photos: Vec<PickedPhoto>,
        hd: bool,
        now: Timestamp,
    ) -> Option<Command> {
        if photos.is_empty() || !self.conversations.contains_key(conv) {
            return None;
        }
        self.account()?;
        let mut items = Vec::with_capacity(photos.len());
        for p in photos {
            let (width, height) = p.dimensions.unwrap_or((0, 0));
            let item = self.start_upload(
                conv,
                p.source,
                p.size,
                AttachmentKind::Image { width, height },
                0,
                now,
            );
            items.push(item);
        }
        for item in &items {
            self.keep_for_retry(AttachCommand::SendPhotos {
                conv: conv.clone(),
                items: vec![item.clone()],
                hd,
            });
        }
        Some(Command::Attach(AttachCommand::SendPhotos {
            conv: conv.clone(),
            items,
            hd,
        }))
    }

    /// Sends each of `files` (source, size in bytes) to `conv` as a file message.
    pub fn send_files(
        &mut self,
        conv: &ConvId,
        files: Vec<(MediaSource, u64)>,
        now: Timestamp,
    ) -> Option<Command> {
        if files.is_empty() || !self.conversations.contains_key(conv) {
            return None;
        }
        self.account()?;
        let items = files
            .into_iter()
            .map(|(source, size)| {
                self.start_upload(conv, source, size, AttachmentKind::File, 0, now)
            })
            .collect::<Vec<_>>();
        for item in &items {
            self.keep_for_retry(AttachCommand::SendFiles {
                conv: conv.clone(),
                items: vec![item.clone()],
            });
        }
        Some(Command::Attach(AttachCommand::SendFiles {
            conv: conv.clone(),
            items,
        }))
    }

    /// Sends each of `videos` to `conv` as a video message (PC `sendVideoMessage`): one pending
    /// video row and one upload chip each. `None` when signed out, `conv` is unknown or nothing
    /// was picked.
    pub fn send_videos(
        &mut self,
        conv: &ConvId,
        videos: Vec<PickedVideo>,
        now: Timestamp,
    ) -> Option<Command> {
        if videos.is_empty() || !self.conversations.contains_key(conv) {
            return None;
        }
        self.account()?;
        let items = videos
            .into_iter()
            .map(|v| {
                let kind = AttachmentKind::Video {
                    width: v.width,
                    height: v.height,
                };
                self.start_upload(conv, v.source, v.size, kind, v.duration_ms, now)
            })
            .collect::<Vec<_>>();
        for item in &items {
            self.keep_for_retry(AttachCommand::SendVideos {
                conv: conv.clone(),
                items: vec![item.clone()],
                cover_ms: 0,
            });
        }
        Some(Command::Attach(AttachCommand::SendVideos {
            conv: conv.clone(),
            items,
            cover_ms: 0,
        }))
    }

    /// Sends video files that cannot go out as video messages: rows and uploads as for
    /// [`State::send_files`], but the command is the videos' one, so that the client takes
    /// their location and device details off first.
    pub fn send_video_files(
        &mut self,
        conv: &ConvId,
        files: Vec<(MediaSource, u64)>,
        now: Timestamp,
    ) -> Option<Command> {
        match self.send_files(conv, files, now)? {
            Command::Attach(AttachCommand::SendFiles { conv, items }) => {
                // Trying again cleans them again.
                for item in &items {
                    self.keep_for_retry(AttachCommand::SendVideos {
                        conv: conv.clone(),
                        items: vec![item.clone()],
                        cover_ms: 0,
                    });
                }
                Some(Command::Attach(AttachCommand::SendVideos {
                    conv,
                    items,
                    cover_ms: 0,
                }))
            }
            other => Some(other),
        }
    }

    /// [`State::send_videos`] for one video whose cover the user chose: its poster is the
    /// picture at `cover_ms`.
    pub fn send_video_with_cover(
        &mut self,
        conv: &ConvId,
        video: PickedVideo,
        cover_ms: u32,
        now: Timestamp,
    ) -> Option<Command> {
        let mut command = self.send_videos(conv, vec![video], now)?;
        if let Command::Attach(AttachCommand::SendVideos {
            items,
            cover_ms: at,
            ..
        }) = &mut command
        {
            *at = cover_ms;
            for item in items.iter() {
                if let Some(AttachCommand::SendVideos { cover_ms: kept, .. }) =
                    self.pending_sends.get_mut(&item.local_id)
                {
                    *kept = cover_ms;
                }
            }
        }
        Some(command)
    }

    /// Sends a recorded voice message (`mp3` bytes, `duration_ms` long) to `conv`. The pending
    /// row plays from the recording itself, kept in the media store under `local_voice_url`.
    pub fn send_voice(
        &mut self,
        conv: &ConvId,
        mp3: Arc<[u8]>,
        duration_ms: u32,
        now: Timestamp,
    ) -> Option<Command> {
        if mp3.is_empty() || !self.conversations.contains_key(conv) {
            return None;
        }
        self.account()?;
        let size = mp3.len() as u64;
        let source = MediaSource::Bytes {
            name: "voice.mp3".to_owned(),
            data: mp3.clone(),
        };
        let item = self.start_upload(conv, source, size, AttachmentKind::Voice, duration_ms, now);
        let url = local_voice_url(item.local_id);
        self.media.insert(url.clone(), super::Media::Loaded(mp3));
        if let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_local(item.local_id)
        {
            window.update(uid, |m| {
                if let MessageBody::Attachment(a) = &mut m.body {
                    a.url = Some(url);
                    a.duration_ms = duration_ms;
                    a.name = String::new();
                }
            });
        }
        let command = AttachCommand::SendVoice {
            conv: conv.clone(),
            item,
            duration_ms,
        };
        self.keep_for_retry(command.clone());
        Some(Command::Attach(command))
    }

    /// Sends the name card of `contact` to `conv`.
    pub fn send_contact_card(
        &mut self,
        conv: &ConvId,
        contact: &UserId,
        now: Timestamp,
    ) -> Option<Command> {
        let card = ContactCard {
            user_id: Some(contact.clone()),
            name: self.display_name(contact).to_owned(),
            avatar_url: self.profile(contact).and_then(|p| p.avatar_url.clone()),
            detail: String::new(),
        };
        let local_id = self.insert_pending(conv, MessageBody::Contact(card), now)?;
        let command = AttachCommand::SendContactCard {
            conv: conv.clone(),
            local_id,
            contact: contact.clone(),
        };
        self.keep_for_retry(command.clone());
        Some(Command::Attach(command))
    }

    /// Sends `card` to `conv` as the official bank card.
    pub fn send_bank_card(
        &mut self,
        conv: &ConvId,
        card: BankCard,
        now: Timestamp,
    ) -> Option<Command> {
        if card.bin.is_empty() || card.account_number.is_empty() {
            return None;
        }
        let body = MessageBody::BankAccount(card.clone());
        let local_id = self.insert_pending(conv, body, now)?;
        Some(Command::Attach(AttachCommand::SendBankCard {
            conv: conv.clone(),
            local_id,
            card,
        }))
    }

    /// Cancels the upload `local_id`; its chip stays until the client reports the failure.
    pub fn cancel_upload(&self, local_id: LocalId) -> Option<Command> {
        self.uploads
            .contains_key(&local_id)
            .then_some(Command::Attach(AttachCommand::Cancel { local_id }))
    }

    /// The attachment events of [`State::apply`].
    pub(in crate::state) fn apply_attach(&mut self, event: AttachEvent) {
        match event {
            AttachEvent::Progress {
                conv: _,
                local_id,
                sent,
                total,
            } => {
                if let Some(u) = self.uploads.get_mut(&local_id) {
                    u.sent = sent;
                    u.total = total;
                }
            }
            AttachEvent::BanksLoaded(banks) => self.banks = banks,
            AttachEvent::PhotoUploaded {
                conv,
                local_id,
                url,
                thumb_url,
                full_url,
            } => self.photo_uploaded(&conv, local_id, url, thumb_url, full_url),
            AttachEvent::Uploaded {
                conv,
                local_id,
                url,
            } => self.file_uploaded(&conv, local_id, url),
        }
    }

    /// Gives the optimistic file or voice row of `local_id` its server URL. A recording's
    /// audio is kept under that URL too, so that it still plays without a download.
    fn file_uploaded(&mut self, conv: &ConvId, local_id: LocalId, url: String) {
        if url.is_empty() {
            return;
        }
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_local(local_id) else {
            return;
        };
        let mut old = None;
        window.update(uid, |m| {
            if let MessageBody::Attachment(a) = &mut m.body {
                old = a.url.replace(url.clone());
            }
        });
        if let Some(audio) = old.and_then(|old| self.media.get(&old).cloned()) {
            self.media.insert(url, audio);
        }
        // The echo may have settled the row before this.
        self.log_message(conv, uid);
    }

    /// Gives the optimistic photo row of `local_id` its pictures.
    fn photo_uploaded(
        &mut self,
        conv: &ConvId,
        local_id: LocalId,
        url: String,
        thumb_url: String,
        full_url: String,
    ) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_local(local_id) else {
            return;
        };
        let opt = |s: String| (!s.is_empty()).then_some(s);
        window.update(uid, |m| {
            if let MessageBody::Attachment(a) = &mut m.body {
                let full = opt(full_url).filter(|f| *f != url);
                a.url = opt(url);
                a.thumb_url = opt(thumb_url);
                a.full_url = full;
            }
        });
    }

    /// An ack or failure ends the upload of that local id.
    pub(in crate::state) fn end_upload(&mut self, event: &ClientEvent) {
        if let ClientEvent::SendAcked { local_id, .. } | ClientEvent::SendFailed { local_id, .. } =
            event
        {
            self.uploads.remove(local_id);
        }
        if let ClientEvent::SendAcked { local_id, .. } = event {
            self.pending_sends.remove(local_id);
        }
    }

    /// Keeps the command of one item until it is acknowledged.
    fn keep_for_retry(&mut self, command: AttachCommand) {
        let id = match &command {
            AttachCommand::SendPhotos { items, .. }
            | AttachCommand::SendFiles { items, .. }
            | AttachCommand::SendVideos { items, .. } => items.first().map(|i| i.local_id),
            AttachCommand::SendVoice { item, .. } => Some(item.local_id),
            AttachCommand::SendContactCard { local_id, .. } => Some(*local_id),
            _ => None,
        };
        if let Some(id) = id {
            self.pending_sends.insert(id, command);
        }
    }

    fn start_upload(
        &mut self,
        conv: &ConvId,
        source: MediaSource,
        size: u64,
        kind: AttachmentKind,
        duration_ms: u32,
        now: Timestamp,
    ) -> OutgoingItem {
        let name = source.name();
        // A photo's or video's name is the caption; a picked or pasted file name is not one.
        let caption = if matches!(
            kind,
            AttachmentKind::Image { .. } | AttachmentKind::Video { .. }
        ) {
            String::new()
        } else {
            name.clone()
        };
        let body = MessageBody::Attachment(Attachment {
            kind,
            name: caption,
            size,
            duration_ms,
            ..Attachment::default()
        });
        // Callers checked the account and the conversation.
        let local_id = self
            .insert_pending(conv, body, now)
            .unwrap_or_else(|| self.next_local_id(now));
        self.uploads.insert(
            local_id,
            Upload {
                conv: conv.clone(),
                local_id,
                name,
                sent: 0,
                total: size,
            },
        );
        OutgoingItem {
            local_id,
            source,
            size,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::domain::{Account, Conversation, ConversationKind};
    use crate::ids::MsgId;

    fn signed_in() -> (State, ConvId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "me".into(),
            phone: None,
            avatar_url: None,
        }));
        let id = ConvId::new("a");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            id.clone(),
            ConversationKind::Direct {
                peer: UserId::new("alice"),
            },
            "alice",
        )]));
        (s, id)
    }

    fn pasted(name: &str) -> PickedPhoto {
        PickedPhoto {
            source: MediaSource::Bytes {
                name: name.into(),
                data: Arc::from(vec![1u8, 2, 3]),
            },
            size: 3,
            dimensions: Some((7, 5)),
        }
    }

    fn attachment(s: &State, conv: &ConvId) -> Attachment {
        let w = s.messages(conv).unwrap();
        match &w.iter().last().unwrap().body {
            MessageBody::Attachment(a) => a.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_video_send_adds_a_pending_video_row_with_its_length_and_no_caption() {
        let (mut s, conv) = signed_in();
        let video = PickedVideo {
            source: MediaSource::Path("/tmp/holiday.mp4".into()),
            size: 5_000,
            width: 640,
            height: 360,
            duration_ms: 12_000,
        };
        let Some(Command::Attach(AttachCommand::SendVideos { items, .. })) =
            s.send_videos(&conv, vec![video], Timestamp(10))
        else {
            panic!("no command");
        };
        assert_eq!(items.len(), 1);
        let a = attachment(&s, &conv);
        assert_eq!(
            a.kind,
            AttachmentKind::Video {
                width: 640,
                height: 360
            }
        );
        assert_eq!((a.size, a.duration_ms), (5_000, 12_000));
        assert_eq!(a.caption(), None);
        // The chip carries the file name and goes away with the ack.
        let chip = s.uploads(&conv).next().unwrap();
        assert_eq!(chip.name, "holiday.mp4");
        assert!(s.send_videos(&conv, Vec::new(), Timestamp(11)).is_none());
        let video = PickedVideo {
            source: MediaSource::Path("clip.mp4".into()),
            size: 1,
            width: 2,
            height: 2,
            duration_ms: 2_000,
        };
        assert!(matches!(
            s.send_video_with_cover(&conv, video, 1_500, Timestamp(12)),
            Some(Command::Attach(AttachCommand::SendVideos {
                cover_ms: 1_500,
                ..
            }))
        ));
    }

    #[test]
    fn a_pasted_photo_row_gets_its_pictures_when_uploaded_and_keeps_them_after_the_ack() {
        let (mut s, conv) = signed_in();
        let Some(Command::Attach(AttachCommand::SendPhotos { items, .. })) =
            s.send_photos(&conv, vec![pasted("clipboard.png")], false, Timestamp(10))
        else {
            panic!("no command");
        };
        let local_id = items[0].local_id;
        // The pending row has the picture's size, no pictures yet and no file-name caption.
        let a = attachment(&s, &conv);
        assert_eq!(
            a.kind,
            AttachmentKind::Image {
                width: 7,
                height: 5
            }
        );
        assert_eq!((a.preview_url(), a.name.as_str()), (None, ""));
        // The upload chip still shows the name.
        assert_eq!(s.uploads(&conv).next().unwrap().name, "clipboard.png");

        s.apply(ClientEvent::Attach(AttachEvent::PhotoUploaded {
            conv: conv.clone(),
            local_id,
            url: "https://cdn/org".into(),
            thumb_url: "https://cdn/thumb".into(),
            full_url: "https://cdn/org".into(),
        }));
        s.apply(ClientEvent::SendAcked {
            conv: conv.clone(),
            local_id,
            server_id: MsgId::new("m1"),
            ts: Timestamp(11),
        });
        let a = attachment(&s, &conv);
        assert_eq!(a.preview_url(), Some("https://cdn/thumb"));
        assert_eq!(a.viewer_url(), Some("https://cdn/org"));
        assert_eq!(a.full_url, None, "same as `url`: no second picture");
        assert_eq!(s.uploads(&conv).count(), 0);
    }

    #[test]
    fn an_uploaded_recording_takes_the_server_url_still_plays_and_is_stored_with_it() {
        let (mut s, conv) = signed_in();
        s.keep_history();
        let mp3: Arc<[u8]> = Arc::from(vec![9u8; 100]);
        let Some(Command::Attach(AttachCommand::SendVoice { item, .. })) =
            s.send_voice(&conv, mp3.clone(), 4200, Timestamp(10))
        else {
            panic!("no command");
        };
        assert_eq!(
            local_voice_id(&local_voice_url(item.local_id)),
            Some(item.local_id)
        );
        assert_eq!(local_voice_id("https://cdn/a.mp3"), None);
        let url = "https://cdn/v.mp3";
        s.apply(ClientEvent::Attach(AttachEvent::Uploaded {
            conv: conv.clone(),
            local_id: item.local_id,
            url: url.into(),
        }));
        assert_eq!(attachment(&s, &conv).url.as_deref(), Some(url));
        assert!(matches!(s.media(url), Some(crate::state::Media::Loaded(a)) if *a == mp3));
        s.take_history_ops();
        s.apply(ClientEvent::SendAcked {
            conv: conv.clone(),
            local_id: item.local_id,
            server_id: MsgId::new("m1"),
            ts: Timestamp(11),
        });
        let stored = s.take_history_ops().into_iter().any(|op| {
            matches!(op, crate::state::HistoryOp::Put { message, .. }
                if matches!(&message.body, MessageBody::Attachment(a)
                    if a.url.as_deref() == Some(url)))
        });
        assert!(stored, "the cache has the server URL");
    }

    #[test]
    fn a_sent_voice_row_plays_from_the_recording_and_keeps_its_length() {
        let (mut s, conv) = signed_in();
        let mp3: Arc<[u8]> = Arc::from(vec![9u8; 100]);
        let Some(Command::Attach(AttachCommand::SendVoice {
            item, duration_ms, ..
        })) = s.send_voice(&conv, mp3.clone(), 4200, Timestamp(10))
        else {
            panic!("no command");
        };
        assert_eq!((duration_ms, item.size), (4200, 100));
        let a = attachment(&s, &conv);
        assert_eq!(a.kind, AttachmentKind::Voice);
        assert_eq!(a.duration_ms, 4200);
        let url = local_voice_url(item.local_id);
        assert_eq!(a.url.as_deref(), Some(url.as_str()));
        // The audio is in the media store, so the voice card plays it without a fetch.
        assert!(matches!(s.media(&url), Some(super::super::Media::Loaded(b)) if *b == mp3));
        assert!(s.request_media(&url).is_none());
        assert_eq!(s.uploads(&conv).count(), 1);
        s.apply(ClientEvent::SendAcked {
            conv: conv.clone(),
            local_id: item.local_id,
            server_id: MsgId::new("m2"),
            ts: Timestamp(11),
        });
        assert_eq!(s.uploads(&conv).count(), 0);
        assert_eq!(attachment(&s, &conv).duration_ms, 4200);
    }

    /// Trying a failed video again cleans it again and keeps the cover the user chose.
    #[test]
    fn a_video_tried_again_goes_the_same_way() {
        let (mut s, conv) = signed_in();
        let video = PickedVideo {
            source: MediaSource::Path("a.mp4".into()),
            size: 1,
            width: 2,
            height: 2,
            duration_ms: 2_000,
        };
        let commands = [
            s.send_video_with_cover(&conv, video, 1_500, Timestamp(10)),
            s.send_video_files(
                &conv,
                vec![(MediaSource::Path("a.heic".into()), 1)],
                Timestamp(11),
            ),
        ];
        for command in commands {
            let Some(Command::Attach(AttachCommand::SendVideos {
                items, cover_ms, ..
            })) = command
            else {
                panic!("no command");
            };
            let local_id = items[0].local_id;
            s.apply(ClientEvent::SendFailed {
                conv: conv.clone(),
                local_id,
                reason: "offline".into(),
            });
            let Some(Command::Attach(AttachCommand::SendVideos {
                items: again,
                cover_ms: kept,
                ..
            })) = s.retry_send(&conv, local_id)
            else {
                panic!("not tried again as a video");
            };
            assert_eq!((again, kept), (items, cover_ms));
        }
    }

    #[test]
    fn a_failed_attachment_is_sent_again_with_the_same_id() {
        let (mut s, conv) = signed_in();
        let Some(Command::Attach(AttachCommand::SendPhotos { items, .. })) = s.send_photos(
            &conv,
            vec![pasted("a.png"), pasted("b.png")],
            true,
            Timestamp(10),
        ) else {
            panic!("no command");
        };
        let local_id = items[1].local_id;
        assert!(s.retry_send(&conv, local_id).is_none(), "still being sent");
        s.apply(ClientEvent::SendFailed {
            conv: conv.clone(),
            local_id,
            reason: "offline".into(),
        });
        let Some(Command::Attach(AttachCommand::SendPhotos { items, hd, .. })) =
            s.retry_send(&conv, local_id)
        else {
            panic!("no retry");
        };
        assert_eq!((items.len(), items[0].local_id, hd), (1, local_id, true));
        assert_eq!(s.uploads(&conv).count(), 2, "the chip is back");
    }

    #[test]
    fn nothing_is_sent_for_an_empty_recording_or_an_unknown_chat() {
        let (mut s, conv) = signed_in();
        assert!(
            s.send_voice(&conv, Arc::from(Vec::new()), 1000, Timestamp(1))
                .is_none()
        );
        let other = ConvId::new("zz");
        assert!(
            s.send_voice(&other, Arc::from(vec![1u8]), 1000, Timestamp(1))
                .is_none()
        );
    }
}
