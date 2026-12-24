//! The message menu's "View details", "Create reminder" and "Assign task" items and what they
//! open (`docs/re/message-actions.md` section 12).

use zalor_model::{ConvId, Message, MessageBody, Mention, MentionKind, State, UserId};

use crate::i18n::t;
use crate::message_log::LogAction;

/// The message's text, when it has one a reminder or task can be made from.
fn text_of(m: &Message) -> Option<&str> {
    m.body.text().filter(|t| !t.trim().is_empty())
}

/// The members a task made from `m` starts with: those the message mentions.
pub fn mentioned(m: &Message) -> Vec<UserId> {
    let MessageBody::RichText(r) = &m.body else {
        return Vec::new();
    };
    let mut out: Vec<UserId> = Vec::new();
    for Mention { uid, kind, .. } in &r.mentions {
        let user = UserId::new(uid.as_str());
        if *kind == MentionKind::User && !out.contains(&user) {
            out.push(user);
        }
    }
    out
}

/// "Create reminder" needs a text message and, in a group, the right to create posts
/// (`lockCreatePost`); "Assign task" needs a text message and somebody to give it to.
pub(crate) fn items(
    ui: &mut egui::Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    selected: Option<&str>,
    actions: &mut Vec<LogAction>,
) {
    if m.server_id.is_none() || text_of(m).is_none() {
        return;
    }
    if !state.task_people(conv).is_empty() && ui.button(t("todo.assign")).clicked() {
        actions.push(LogAction::AssignTask {
            uid: m.uid,
            selected: selected.map(str::to_owned),
        });
        ui.close();
    }
    if crate::group_tools::may_create(state, crate::group_tools::ToolKind::Reminder, conv)
        && ui.button(t("tools.create_reminder")).clicked()
    {
        actions.push(LogAction::Remind(m.uid));
        ui.close();
    }
}

/// The reminder dialog filled in from message `uid` (the content is the message's text).
pub(crate) fn reminder_intent(
    state: &State,
    conv: &ConvId,
    uid: u64,
) -> Option<crate::group_tools::Intent> {
    let m = state.messages(conv)?.by_uid(uid)?;
    let title: String = text_of(m)?
        .chars()
        .take(zalor_model::group_tools::TOPIC_MAX_TEXT)
        .collect();
    let form = crate::group_tools::forms::ReminderForm {
        title,
        ..Default::default()
    };
    Some(crate::group_tools::Intent::Open(
        crate::group_tools::ToolDialog::Reminder {
            conv: conv.clone(),
            form,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, MsgId, RichText,
        Timestamp,
    };

    /// A signed-in state with a direct chat "a" holding one message from the peer.
    pub(crate) fn state_with(body: MessageBody) -> (State, ConvId, u64) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("a");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("bob"),
            },
            "Bob",
        )]));
        s.apply(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: vec![IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("bob"),
                ts: Timestamp::from_millis(1_700_000_000_000),
                body,
                reactions: Default::default(),
            }],
            has_older: false,
        });
        let uid = s
            .messages(&conv)
            .unwrap()
            .by_server_id(&MsgId::new("m1"))
            .unwrap()
            .uid;
        (s, conv, uid)
    }

    #[test]
    fn a_reminder_is_filled_in_from_the_message() {
        use crate::group_tools::{Intent, ToolDialog};
        let (s, conv, uid) = state_with(MessageBody::Text("call mum at 5".into()));
        let Some(Intent::Open(ToolDialog::Reminder { form, .. })) = reminder_intent(&s, &conv, uid)
        else {
            panic!("a reminder dialog");
        };
        assert_eq!(form.title, "call mum at 5");
        assert!(form.editing.is_none());
        assert!(reminder_intent(&s, &conv, uid + 99).is_none());
    }

    #[test]
    fn a_task_starts_with_the_mentioned_members() {
        let mention = |uid: &str, kind| Mention {
            uid: uid.into(),
            pos: 0,
            len: 1,
            kind,
        };
        let m = Message {
            uid: 1,
            local_id: None,
            server_id: None,
            sender: UserId::new("u"),
            outgoing: false,
            ts: zalor_model::Timestamp::from_millis(1),
            body: MessageBody::RichText(RichText {
                mentions: vec![
                    mention("a", MentionKind::User),
                    mention("-1", MentionKind::All),
                    mention("a", MentionKind::User),
                ],
                ..RichText::plain("x")
            }),
            status: zalor_model::DeliveryStatus::Sent,
            reactions: Default::default(),
            rev: 0,
        };
        assert_eq!(mentioned(&m), [UserId::new("a")]);
    }
}
