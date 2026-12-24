//! The long dialogs, with enough in them to fill a phone held sideways: their main buttons are
//! in view without scrolling ([`fits_a_finger`]).

use zalor_model::{
    ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
    Profile, Reactions, State, Timestamp, UserId,
};

use crate::responsive_tests::{fits_a_finger, signed_in_model, signed_in_state};

const PEOPLE: usize = 20;

/// Fills `state` with friends, their chats and as many groups, and a message in the first.
fn crowd(state: &mut State) {
    let name = |i: usize| format!("Nguyễn Thị Phương Thảo Rất Dài {i}");
    let profiles: Vec<Profile> = (0..PEOPLE)
        .map(|i| Profile {
            user_id: UserId::new(format!("u{i}")),
            display_name: name(i),
            avatar_url: None,
        })
        .collect();
    state.apply(ClientEvent::ProfilesLoaded(profiles));
    let direct = (0..PEOPLE).map(|i| {
        let peer = UserId::new(format!("u{i}"));
        let kind = ConversationKind::Direct { peer };
        Conversation::new(ConvId::new(format!("u{i}")), kind, name(i))
    });
    let groups = (0..PEOPLE).map(|i| {
        let kind = ConversationKind::Group { member_count: 3 };
        Conversation::new(ConvId::new(format!("g{i}")), kind, name(i))
    });
    state.apply(ClientEvent::ConversationsLoaded(
        direct.chain(groups).collect(),
    ));
    state.apply(ClientEvent::MessageReceived {
        conv: ConvId::new("u0"),
        message: IncomingMessage {
            server_id: MsgId::new("m1"),
            local_id: None,
            sender: UserId::new("u0"),
            ts: Timestamp(1),
            body: MessageBody::Text("A message that goes on for a while. ".repeat(6)),
            reactions: Reactions::default(),
        },
    });
}

fn crowded() -> State {
    let mut state = signed_in_state();
    crowd(&mut state);
    state
}

#[test]
fn the_people_pickers_keep_their_buttons_in_view() {
    let state = crowded();
    let conv = ConvId::new("u0");
    let uid = state.messages(&conv).unwrap().iter().next().unwrap().uid;
    let mut new_group = crate::new_group::NewGroupDialog::default();
    fits_a_finger("new group", |ui| {
        new_group.show(ui.ctx(), &state);
    });
    let mut add = crate::member_dialog::AddMemberDialog::new(ConvId::new("g0"));
    fits_a_finger("add members", |ui| {
        add.show(ui.ctx(), &state);
    });
    let mut forward = crate::forward_dialog::ForwardDialog::new(conv.clone(), uid);
    fits_a_finger("forward", |ui| {
        forward.show(ui.ctx(), &state);
    });
}

#[test]
fn the_group_invitations_keep_their_buttons_in_view() {
    use crate::group_invite::{GroupInviteUi, Request};
    for (what, request) in [
        ("add to groups", Request::AddToGroups(UserId::new("u1"))),
        (
            "share link",
            Request::ShareLink {
                conv: ConvId::new("g0"),
                to: Vec::new(),
            },
        ),
    ] {
        let (model, _commands) = signed_in_model();
        crowd(model.lock().state_mut());
        let mut invite = GroupInviteUi::default();
        let mut asked = 0;
        fits_a_finger(what, |ui| {
            // Each size has its own context, which keeps the dialog that is open.
            if asked == 0 {
                crate::group_invite::request(ui.ctx(), request.clone());
                asked = 1;
            }
            invite.show(ui.ctx(), &mut model.lock());
        });
    }
}

#[test]
fn the_chat_row_dialogs_keep_their_buttons_in_view() {
    use crate::row_dialogs::{Extra, RowDialogs};
    for extra in [
        Extra::AddToGroup,
        Extra::Nickname,
        Extra::Unfriend,
        Extra::Report,
    ] {
        let (model, _commands) = signed_in_model();
        crowd(model.lock().state_mut());
        let mut dialogs = RowDialogs::default();
        dialogs.open(extra, &ConvId::new("u0"), model.lock().state());
        fits_a_finger(extra.label_key(), |ui| {
            dialogs.show(ui.ctx(), &mut model.lock());
        });
    }
    let (model, _commands) = signed_in_model();
    let mut dialogs = RowDialogs::default();
    dialogs.open_pin(None);
    fits_a_finger("new hidden-chat PIN", |ui| {
        dialogs.show(ui.ctx(), &mut model.lock());
    });
}

#[test]
fn the_message_dialogs_keep_their_buttons_in_view() {
    let state = crowded();
    let conv = ConvId::new("u0");
    let uid = state.messages(&conv).unwrap().iter().next().unwrap().uid;
    let mut report = crate::msg_dialogs::MsgDialog::report(conv.clone(), uid);
    fits_a_finger("report a message", |ui| {
        report.show(ui.ctx(), &state, &conv);
    });
}

#[test]
fn the_account_dialogs_keep_their_buttons_in_view() {
    use zalor_model::app_lock::LockStore;
    let mut store = std::sync::Arc::new(LockStore::default());
    let mut lock = crate::app_lock_ui::AppLock::new(&store);
    lock.open_dialog("me", &store);
    fits_a_finger("set a passcode", |ui| {
        lock.show_dialogs(ui.ctx(), Some("me"), &mut store, 0.0);
    });
}

#[test]
fn the_picker_of_my_documents_keeps_its_buttons_in_view() {
    let state = crowded();
    let mut picker = crate::my_docs_picker::MyDocsPicker::default();
    fits_a_finger("my documents", |ui| {
        picker.show(ui.ctx(), &state);
    });
}
