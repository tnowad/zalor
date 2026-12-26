//! The message menu's "View details", "Report", "Create reminder", "Assign task" and "Quote"
//! items (`docs/re/message-actions.md` section 12).

use zalor_model::partial_quote::{self, QuoteRefusal};
use zalor_model::{ConvId, Mention, MentionKind, Message, MessageBody, Quote, State, UserId};

use crate::i18n::t;
use crate::message_log::LogAction;

fn double_click_id() -> egui::Id {
    egui::Id::unique("zalor-double-click-reply")
}

/// "Double click near a message to reply" (`double_click_reply`): on unless turned off, as on
/// the PC.
pub fn set_double_click_reply(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(double_click_id(), on));
}

pub(crate) fn double_click_reply(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(double_click_id())).unwrap_or(true)
}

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

/// The reply to the selected part of message `m` (`selected`, starting near `at`): `None`
/// when the message or chat does not allow it, so the plain "Reply" stays. Text messages only,
/// and not in end-to-end encrypted chats (their reply form for a part is not known).
pub(crate) fn partial_quote_of(
    state: &State,
    conv: &ConvId,
    m: &Message,
    selected: &str,
    at: u32,
) -> Option<Result<Quote, QuoteRefusal>> {
    if state.e2ee(conv).is_some() {
        return None;
    }
    let mentions = match &m.body {
        MessageBody::RichText(r) => r.mentions.as_slice(),
        _ => &[],
    };
    let text = text_of(m)?;
    let range = partial_quote::locate(text, selected, at, mentions)?;
    let part = partial_quote::slice(text, range)?;
    if part.len() > partial_quote::MAX_QUOTE_BYTES {
        return Some(Err(QuoteRefusal::TooLarge));
    }
    let mut quote = crate::composer::quote_of(m)?;
    part.clone_into(&mut quote.preview);
    quote.partial = Some(range);
    Some(Ok(quote))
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
    if m.server_id.is_none() || m.body.is_notice() || matches!(m.body, MessageBody::Recalled) {
        return;
    }
    if crate::components::menu::entry(ui, crate::icons::INFO, t("msg.view_details")).clicked() {
        actions.push(LogAction::Details(m.uid));
        ui.close();
    }
    if state.may_report_message(conv, m)
        && crate::components::menu::entry(ui, crate::icons::WARNING_CIRCLE, t("msg.report"))
            .clicked()
    {
        actions.push(LogAction::Report(m.uid));
        ui.close();
    }
    #[cfg(not(target_arch = "wasm32"))]
    group_avatar_item(ui, state, conv, m, actions);
    #[cfg(not(target_arch = "wasm32"))]
    platform_items(ui, state.sharing_blocked(conv), m, actions);
    if let Some(text) = text_of(m) {
        outward_items(ui, state, conv, m, text);
        text_items(ui, state, conv, m, text, selected, actions);
    }
    // Last, so that what was in reach of a short window stays there.
    if !state.is_hidden(conv)
        && let Some(id) = &m.server_id
        && crate::components::menu::entry(ui, crate::icons::CLOCK, t("snooze.message")).clicked()
    {
        crate::snooze::request(ui.ctx(), conv.clone(), Some(id.clone()));
        ui.close();
    }
}

/// What only a message with words offers.
fn text_items(
    ui: &mut egui::Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    text: &str,
    selected: Option<&str>,
    actions: &mut Vec<LogAction>,
) {
    crate::speech_ui::menu_item(ui, text);
    if !state.task_people(conv).is_empty()
        && crate::components::menu::entry(ui, crate::icons::LIST_CHECKS, t("todo.assign")).clicked()
    {
        actions.push(LogAction::AssignTask {
            uid: m.uid,
            selected: selected.map(str::to_owned),
        });
        ui.close();
    }
    if crate::group_tools::may_create(state, crate::group_tools::ToolKind::Reminder, conv)
        && crate::components::menu::entry(ui, crate::icons::ALARM, t("tools.create_reminder"))
            .clicked()
    {
        actions.push(LogAction::Remind(m.uid));
        ui.close();
    }
}

/// "Share" on a message's words and "Add to calendar" on one that names a time to come, where
/// there is a platform (a phone).
fn outward_items(ui: &mut egui::Ui, state: &State, conv: &ConvId, m: &Message, text: &str) {
    let Some(platform) = crate::platform::get() else {
        return;
    };
    // What may not be copied may not be shared either.
    if !state.sharing_blocked(conv)
        && crate::components::menu::entry(ui, crate::icons::ARROW_SQUARE_OUT, t("platform.share"))
            .clicked()
    {
        platform.share(Some(text), &[]);
        ui.close();
    }
    if let Some(event) = calendar_event(state, conv, m.uid, text, crate::time_fmt::now())
        && crate::components::menu::entry(ui, crate::icons::CLOCK, t("tools.to_calendar")).clicked()
    {
        platform.add_to_calendar(&event);
        ui.close();
    }
}

/// The event for the time message `uid` names, titled with its words. None for a hidden chat or
/// a message that disappears.
fn calendar_event(
    state: &State,
    conv: &ConvId,
    uid: u64,
    text: &str,
    now: zalor_model::Timestamp,
) -> Option<crate::platform::CalendarEvent> {
    let begin_ms = crate::conversation::date_offer::named_in(state, conv, uid, now)?;
    let title = text
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(zalor_model::group_tools::TOPIC_MAX_TEXT)
        .collect();
    Some(crate::platform::CalendarEvent {
        title,
        begin_ms,
        repeat: None,
    })
}

/// "Share" and "Save to gallery" on an attachment, where there is a platform (a phone).
#[cfg(not(target_arch = "wasm32"))]
fn platform_items(ui: &mut egui::Ui, blocked: bool, m: &Message, actions: &mut Vec<LogAction>) {
    let MessageBody::Attachment(a) = &m.body else {
        return;
    };
    let Some(url) = a.viewer_url() else {
        return;
    };
    if crate::platform::get().is_none() {
        return;
    }
    // A photo's `name` is its caption: the file is named as in the link.
    let name = if a.name.is_empty() || a.kind.picture_size().is_some() {
        url.split(['?', '#'])
            .next()
            .and_then(|p| p.rsplit('/').next())
            .filter(|n| n.contains('.'))
            .unwrap_or("download")
            .to_owned()
    } else {
        a.name.clone()
    };
    for &(action, key) in platform_actions(a.kind, blocked) {
        if crate::components::menu::entry(ui, crate::message_log::file_icon(action), t(key))
            .clicked()
        {
            actions.push(LogAction::FileAction {
                url: url.to_owned(),
                name: name.clone(),
                action,
            });
            ui.close();
        }
    }
}

/// What [`platform_items`] offers; block sharing keeps photos and videos in their chat.
#[cfg(not(target_arch = "wasm32"))]
fn platform_actions(
    kind: zalor_model::AttachmentKind,
    blocked: bool,
) -> &'static [(crate::files::FileAction, &'static str)] {
    use crate::files::FileAction;
    const ALL: &[(FileAction, &str)] = &[
        (FileAction::Share, "platform.share"),
        (FileAction::SaveToGallery, "platform.save_gallery"),
    ];
    if !zalor_model::sharing::protected(kind) {
        &ALL[..1]
    } else if blocked {
        &[]
    } else {
        ALL
    }
}

/// "Set as group avatar" on a picture, for who may change the group's picture.
#[cfg(not(target_arch = "wasm32"))]
fn group_avatar_item(
    ui: &mut egui::Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    actions: &mut Vec<LogAction>,
) {
    use zalor_model::AttachmentKind;
    let MessageBody::Attachment(a) = &m.body else {
        return;
    };
    let Some(url) = a
        .viewer_url()
        .filter(|_| matches!(a.kind, AttachmentKind::Image { .. }))
    else {
        return;
    };
    let group = state
        .conversation(conv)
        .is_some_and(zalor_model::Conversation::is_group);
    if group
        && state.may(conv, zalor_model::group_admin::Action::ChangeInfo)
        && crate::components::menu::entry(ui, crate::icons::IMAGE, t("msg.set_group_avatar"))
            .clicked()
    {
        actions.push(LogAction::FileAction {
            url: url.to_owned(),
            name: "group-avatar.jpg".to_owned(),
            action: crate::files::FileAction::GroupAvatar,
        });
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
    let mut form = crate::group_tools::forms::ReminderForm {
        title,
        ..Default::default()
    };
    // A time the message names is filled in, to be checked before it is sent.
    let now = crate::time_fmt::now();
    if let Some(at) = crate::conversation::date_offer::named_in(state, conv, uid, now) {
        use crate::group_tools::time::{Quick, TimeInput};
        form.time = TimeInput::at(zalor_model::Timestamp(at), Quick::Other);
    }
    Some(crate::group_tools::Intent::Open(
        crate::group_tools::ToolDialog::Reminder {
            conv: conv.clone(),
            form,
        },
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn block_sharing_keeps_pictures_off_the_phone_menu() {
        use zalor_model::AttachmentKind;
        let photo = AttachmentKind::Image {
            width: 1,
            height: 1,
        };
        assert_eq!(platform_actions(photo, false).len(), 2);
        assert!(platform_actions(photo, true).is_empty());
        assert_eq!(platform_actions(AttachmentKind::File, true).len(), 1);
    }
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
                reactions: zalor_model::Reactions::default(),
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
    fn a_time_a_message_names_makes_a_calendar_event() {
        let words = "Họp 9h ngày mai\nphòng 2";
        let (s, conv, uid) = state_with(MessageBody::Text(words.into()));
        let sent = Timestamp::from_millis(1_700_000_000_000);
        let event = calendar_event(&s, &conv, uid, words, sent).unwrap();
        assert_eq!(event.title, "Họp 9h ngày mai");
        assert!(event.begin_ms > sent.millis());
        // Once the time has passed there is nothing to add.
        let later = Timestamp::from_millis(event.begin_ms + 1);
        assert!(calendar_event(&s, &conv, uid, words, later).is_none());
        let (s, conv, uid) = state_with(MessageBody::Text("hello".into()));
        assert!(calendar_event(&s, &conv, uid, "hello", sent).is_none());
    }

    #[test]
    fn a_selection_becomes_a_partial_quote() {
        let (s, conv, uid) = state_with(MessageBody::Text("see you at five".into()));
        let m = s.messages(&conv).unwrap().by_uid(uid).unwrap();
        let quote = partial_quote_of(&s, &conv, m, "at five", 8)
            .unwrap()
            .unwrap();
        assert_eq!(quote.preview, "at five");
        assert_eq!(quote.text, "see you at five");
        assert_eq!(quote.partial.map(|p| (p.pos, p.len)), Some((8, 7)));
        assert!(partial_quote_of(&s, &conv, m, "not there", 0).is_none());
        let long = "x".repeat(partial_quote::MAX_QUOTE_BYTES + 1);
        let (s, conv, uid) = state_with(MessageBody::Text(long.clone()));
        let m = s.messages(&conv).unwrap().by_uid(uid).unwrap();
        assert_eq!(
            partial_quote_of(&s, &conv, m, &long, 0),
            Some(Err(QuoteRefusal::TooLarge))
        );
    }

    #[test]
    fn only_the_peers_message_can_be_reported() {
        use zalor_model::{Command, ListCommand, ReportReason};
        let (mut s, conv, uid) = state_with(MessageBody::Text("buy now".into()));
        assert!(
            s.report_message(&conv, uid, ReportReason::Other, " ")
                .is_none()
        );
        let Some(Command::List(ListCommand::ReportMessage {
            quoted,
            msg,
            reason,
            ..
        })) = s.report_message(&conv, uid, ReportReason::Scam, "")
        else {
            panic!("a report");
        };
        assert_eq!(
            (quoted.as_str(), msg.as_str(), reason),
            ("buy now", "m1", 3)
        );
        // One report at a time.
        assert!(
            s.report_message(&conv, uid, ReportReason::Scam, "")
                .is_none()
        );
    }

    #[test]
    fn the_message_dialogs_draw_and_close_with_their_message() {
        use crate::msg_dialogs::MsgDialog;
        let (s, conv, uid) = state_with(MessageBody::Text("hi".into()));
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        for (mut dialog, other) in [
            (MsgDialog::details(conv.clone(), uid), ConvId::new("b")),
            (MsgDialog::report(conv.clone(), uid), ConvId::new("b")),
        ] {
            let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(dialog.show(ui.ctx(), &s, &conv), (None, false));
                assert!(dialog.show(ui.ctx(), &s, &other).1);
            });
            frame.textures_delta.clear();
        }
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
            reactions: zalor_model::Reactions::default(),
            rev: 0,
        };
        assert_eq!(mentioned(&m), [UserId::new("a")]);
    }
}
