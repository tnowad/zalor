//! The pictures of a conversation, in the order of the image viewer's photo list.
//!
//! Zalo PC's viewer (`media-viewer__footer`, `SELECT_PREVIOUS_ITEM` / `SELECT_NEXT_ITEM`,
//! `docs/re/media-viewer-downloads.md`) walks every photo of the conversation and shows a strip
//! of their thumbnails that the user can hide (`STR_HIDE_PV_SLIDER` / `STR_SHOW_PV_SLIDER`);
//! each photo remembers its message, so the viewer can forward it, show who sent it and when,
//! and jump to it in the chat.

use crate::domain::{AttachmentKind, MessageBody};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::state::State;

/// One picture of the viewer's list.
#[derive(Clone, PartialEq, Eq)]
pub struct ViewerPicture {
    /// The message's stable row id (what forwarding takes).
    pub uid: u64,
    /// The message's server id once the server knows it (what jumping to it takes).
    pub msg: Option<MsgId>,
    /// The full-size picture.
    pub url: String,
    /// The small picture of the strip (the chat's thumbnail), else the full-size one.
    pub thumb_url: String,
    /// An animated GIF.
    pub gif: bool,
    pub sender: UserId,
    pub ts: Timestamp,
}

zalo_redact::redacted_debug!(struct ViewerPicture { uid, msg, gif, sender, ts });

impl State {
    /// The photos and GIFs of `conv`'s loaded history, oldest first (the viewer's list).
    pub fn viewer_pictures(&self, conv: &ConvId) -> Vec<ViewerPicture> {
        let Some(window) = self.messages(conv) else {
            return Vec::new();
        };
        window
            .iter()
            .filter_map(|m| {
                let MessageBody::Attachment(a) = &m.body else {
                    return None;
                };
                let gif = matches!(a.kind, AttachmentKind::Gif { .. });
                if !(gif || matches!(a.kind, AttachmentKind::Image { .. })) {
                    return None;
                }
                let url = a.viewer_url()?.to_owned();
                Some(ViewerPicture {
                    uid: m.uid,
                    msg: m.server_id.clone(),
                    thumb_url: a.preview_url().map_or_else(|| url.clone(), str::to_owned),
                    url,
                    gif,
                    sender: m.sender.clone(),
                    ts: m.ts,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Account, Attachment, ConversationKind, IncomingMessage};
    use crate::event::ClientEvent;
    use crate::reactions::Reactions;

    fn photo(server: &str, sender: &str, ts: i64, kind: AttachmentKind) -> IncomingMessage {
        IncomingMessage {
            server_id: MsgId::new(server),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(ts),
            body: MessageBody::Attachment(Attachment {
                kind,
                url: Some(format!("https://p.test/{server}.jpg")),
                thumb_url: Some(format!("https://p.test/{server}-t.jpg")),
                full_url: (server == "m3").then(|| "https://p.test/m3-full.jpg".to_owned()),
                ..Attachment::default()
            }),
            reactions: Reactions::default(),
        }
    }

    #[test]
    fn lists_the_photos_and_gifs_of_the_conversation_in_order() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut c = crate::domain::Conversation::new(
            ConvId::new("a"),
            ConversationKind::Direct {
                peer: UserId::new("alice"),
            },
            "Alice",
        );
        c.last_activity = Timestamp(1);
        s.apply(ClientEvent::ConversationsLoaded(vec![c]));
        let conv = ConvId::new("a");
        let image = AttachmentKind::Image {
            width: 1,
            height: 1,
        };
        for m in [
            photo("m1", "alice", 10, image),
            photo(
                "m2",
                "me",
                20,
                AttachmentKind::Video {
                    width: 1,
                    height: 1,
                },
            ),
            photo("m3", "alice", 30, image),
            photo(
                "m4",
                "alice",
                40,
                AttachmentKind::Gif {
                    width: 1,
                    height: 1,
                },
            ),
        ] {
            s.apply(ClientEvent::MessageReceived {
                conv: conv.clone(),
                message: m,
            });
        }
        let pics = s.viewer_pictures(&conv);
        let urls: Vec<_> = pics.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://p.test/m1.jpg",
                "https://p.test/m3-full.jpg",
                "https://p.test/m4.jpg"
            ],
            "the video is not a picture; the full-size URL wins"
        );
        assert_eq!(pics[0].thumb_url, "https://p.test/m1-t.jpg");
        assert_eq!(pics[0].msg, Some(MsgId::new("m1")));
        assert_eq!(
            (pics[1].sender.as_str(), pics[1].ts),
            ("alice", Timestamp(30))
        );
        assert!(pics[2].gif && !pics[0].gif);
        assert_eq!(s.viewer_pictures(&ConvId::new("none")), Vec::new());
    }
}
