//! The made-up chats, people and history.

use super::{ME, SAMPLES, Shared};
use zalor_model::{
    Attachment, AttachmentKind, ClientEvent, Command, ConvId, Conversation, ConversationKind,
    IncomingMessage, MessageBody, MsgId, PinnedMessage, Preview, Profile, Reactions, Sticker,
    Timestamp, UserId,
};

// ---- fake data -------------------------------------------------------------------------------

pub(super) struct FakeConv {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) group: bool,
    /// For direct chats, the single peer.
    pub(super) members: &'static [(&'static str, &'static str)],
    pub(super) history: u32,
    pub(super) unread: u32,
    pub(super) pinned: bool,
}

impl FakeConv {
    pub(super) fn direct_peer(&self) -> Option<&'static str> {
        (!self.group).then(|| self.members[0].0)
    }

    pub(super) fn kind(&self) -> ConversationKind {
        if self.group {
            ConversationKind::Group {
                member_count: u32::try_from(self.members.len()).unwrap_or(0) + 1,
            }
        } else {
            ConversationKind::Direct {
                peer: UserId::new(self.members[0].0),
            }
        }
    }

    pub(super) fn summary(&self, epoch: i64) -> Conversation {
        let mut c = Conversation::new(ConvId::new(self.id), self.kind(), self.name);
        let last = history_message(self, self.history - 1, epoch);
        c.last_activity = last.ts;
        c.last_message = Some(Preview {
            sender: last.sender,
            text: last.body.preview_text(),
            ts: last.ts,
        });
        c.unread = self.unread;
        c.pin_ts = self.pinned.then_some(1);
        if self.group {
            c.top_members = self
                .members
                .iter()
                .take(3)
                .map(|(id, name)| zalor_model::TopMember {
                    user_id: UserId::new(*id),
                    name: (*name).to_owned(),
                    avatar_url: None,
                })
                .collect();
        }
        c
    }
}

pub(super) fn catalog() -> Vec<FakeConv> {
    vec![
        FakeConv {
            id: "lan",
            name: "Nguyễn Thị Lan",
            group: false,
            members: &[("u-lan", "Nguyễn Thị Lan")],
            history: 95,
            unread: 2,
            pinned: false,
        },
        FakeConv {
            id: "nhom-gia-dinh",
            name: "Nhóm Gia Đình",
            group: true,
            members: &[
                ("u-bo", "Bố"),
                ("u-me2", "Mẹ"),
                ("u-em", "Em Út"),
                ("u-chi", "Chị Hai"),
            ],
            history: 60,
            unread: 5,
            pinned: true,
        },
        FakeConv {
            id: "minh",
            name: "Trần Văn Minh",
            group: false,
            members: &[("u-minh", "Trần Văn Minh")],
            history: 12,
            unread: 0,
            pinned: false,
        },
        FakeConv {
            id: "du-an",
            name: "Dự án zalor",
            group: true,
            members: &[
                ("u-minh", "Trần Văn Minh"),
                ("u-hoa", "Lê Ngọc Hoa"),
                ("u-dung", "Phạm Dũng"),
            ],
            history: 40,
            unread: 0,
            pinned: false,
        },
        FakeConv {
            id: "hoa",
            name: "Lê Ngọc Hoa",
            group: false,
            members: &[("u-hoa", "Lê Ngọc Hoa")],
            history: 3,
            unread: 0,
            pinned: false,
        },
    ]
}

pub(super) fn profiles() -> Vec<Profile> {
    let mut out: Vec<Profile> = Vec::new();
    for conv in catalog() {
        for (uid, name) in conv.members {
            if !out.iter().any(|p| p.user_id.as_str() == *uid) {
                out.push(Profile {
                    user_id: UserId::new(*uid),
                    display_name: (*name).to_owned(),
                    avatar_url: None,
                });
            }
        }
    }
    out
}

/// Message `i` (0 = oldest) of a fake conversation's history.
pub(super) fn history_message(conv: &FakeConv, i: u32, epoch: i64) -> IncomingMessage {
    const STEP_MS: i64 = 37 * 60 * 1000;
    let ts = Timestamp(epoch - i64::from(conv.history - i) * STEP_MS);
    let me = i.is_multiple_of(3);
    let sender = if me {
        UserId::new(ME)
    } else {
        let (uid, _) = conv.members[(i as usize) % conv.members.len()];
        UserId::new(uid)
    };
    let body = match i % 17 {
        5 => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::File,
            name: format!("báo-cáo-{i}.pdf"),
            size: 180_000 + u64::from(i) * 1_000,
            url: None,
            ..Attachment::default()
        }),
        11 => MessageBody::Sticker(Sticker {
            id: u64::from(i),
            category: 1,
            url: None,
        }),
        _ => MessageBody::Text(SAMPLES[(i as usize) % SAMPLES.len()].to_owned()),
    };
    let mut reactions = Reactions::default();
    if i % 7 == 2 {
        reactions.add("❤", &UserId::new(conv.members[0].0), 2);
        reactions.add("😆", &UserId::new(conv.members[0].0), 1);
    }
    IncomingMessage {
        server_id: MsgId::new(format!("{}-h{i}", conv.id)),
        local_id: None,
        sender,
        ts,
        body,
        reactions,
    }
}

/// The pin commands: one pinned message per conversation, pins and unpins always succeed.
pub(super) fn fake_pin_command(shared: &Shared, command: Command) {
    let event = match command {
        Command::LoadPins { conv } => {
            let pins = fake_pin(&conv, shared.epoch).into_iter().collect();
            ClientEvent::PinsLoaded { conv, pins }
        }
        Command::Pin { conv, msg } | Command::PinToTop { conv, msg } => {
            match pin_for(&conv, &msg, shared.epoch) {
                Some(pin) => ClientEvent::PinAdded { conv, pin },
                None => ClientEvent::PinFailed {
                    conv,
                    msg,
                    reason: "Could not pin the message: unknown in the demo.".into(),
                },
            }
        }
        Command::Unpin { conv, msg } => ClientEvent::PinRemoved { conv, msg },
        _ => return,
    };
    shared.emit(event);
}

/// A pinned message for the history message `msg` of `conv` (ids `<conv>-h<i>`).
pub(super) fn pin_for(conv: &ConvId, msg: &MsgId, epoch: i64) -> Option<PinnedMessage> {
    let fake = catalog().into_iter().find(|c| c.id == conv.as_str())?;
    let i: u32 = msg.as_str().rsplit_once("-h")?.1.parse().ok()?;
    let m = history_message(&fake, i, epoch);
    Some(PinnedMessage {
        msg: msg.clone(),
        sender: m.sender,
        sender_name: String::new(),
        preview: m.body.preview_text(),
        ts: m.ts,
        pinned_at: Timestamp(epoch),
        pinned_by: Some(UserId::new(ME)),
        picture: None,
    })
}

/// The demo's pinned message: the second history message of each conversation that has one.
pub(super) fn fake_pin(conv: &ConvId, epoch: i64) -> Option<PinnedMessage> {
    pin_for(conv, &MsgId::new(format!("{conv}-h1")), epoch)
}

/// The page of up to `limit` messages before `before` (newest page when `None`).
pub(super) fn history_page(
    conv: &ConvId,
    before: Option<&MsgId>,
    limit: u32,
    epoch: i64,
) -> ClientEvent {
    let Some(fake) = catalog().into_iter().find(|c| c.id == conv.as_str()) else {
        return ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: Vec::new(),
            has_older: false,
        };
    };
    let end = before
        .and_then(|id| id.as_str().rsplit_once("-h"))
        .and_then(|(_, n)| n.parse::<u32>().ok())
        .unwrap_or(fake.history)
        .min(fake.history);
    let start = end.saturating_sub(limit);
    ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: (start..end)
            .map(|i| history_message(&fake, i, epoch))
            .collect(),
        has_older: start > 0,
    }
}

/// The scripted backend accepts every chat-list action (there is no server to refuse it) and
/// has two labels to show.
pub(super) fn fake_list_command(shared: &Shared, c: zalor_model::ListCommand) {
    use zalor_model::{Label, ListCommand, ListEvent};
    if matches!(c, ListCommand::LoadLabels) {
        shared.emit(ClientEvent::List(ListEvent::PinLimits(
            zalor_model::list_actions::PinLimits {
                focused: 5,
                other: 5,
            },
        )));
    }
    let event = match c {
        ListCommand::LoadLabels => ListEvent::LabelsLoaded {
            labels: vec![
                Label {
                    id: 1,
                    text: "Work".into(),
                    color: "#E55039".into(),
                    ..Label::default()
                },
                Label {
                    id: 2,
                    text: "Family".into(),
                    color: "#27AE60".into(),
                    offset: 1,
                    ..Label::default()
                },
            ],
            version: 1,
        },
        ListCommand::SaveLabels {
            ticket, version, ..
        } => ListEvent::LabelsSaved {
            ticket,
            version: version + 1,
        },
        ListCommand::Pin { ticket, .. }
        | ListCommand::MarkUnread { ticket, .. }
        | ListCommand::Archive { ticket, .. }
        | ListCommand::Hide { ticket, .. }
        | ListCommand::SetNickname { ticket, .. }
        | ListCommand::Delete { ticket, .. } => ListEvent::Settled {
            ticket,
            error: None,
        },
        ListCommand::SearchStored { query, .. } => ListEvent::StoredHits {
            query,
            hits: Vec::new(),
            scope: zalor_model::list_actions::SearchScope::default(),
        },
        // Mutes live in the settings; the demo has no server list to mirror them on.
        ListCommand::SetMute { .. } => return,
        ListCommand::SetHiddenPin { ticket, hash } => {
            shared.emit(ClientEvent::List(ListEvent::HiddenPin(Some(hash))));
            ListEvent::Settled {
                ticket,
                error: None,
            }
        }
        ListCommand::Report { ticket, .. } | ListCommand::ReportMessage { ticket, .. } => {
            ListEvent::Reported { ticket }
        }
    };
    shared.emit(ClientEvent::List(event));
}
