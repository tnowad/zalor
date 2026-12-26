use zalor_model::{
    Account, ClientEvent, Conversation, ConversationKind, ListEvent, Timestamp, UserId,
};

use super::*;

fn chat(id: &str, unread: u32, at: i64) -> Conversation {
    let kind = ConversationKind::Direct {
        peer: UserId::new(id),
    };
    let mut chat = Conversation::new(ConvId::new(id), kind, format!("name {id}"));
    chat.unread = unread;
    chat.last_activity = Timestamp::from_millis(at);
    chat
}

fn state(chats: Vec<Conversation>) -> State {
    let mut state = State::default();
    let me = Account {
        user_id: UserId::new("me"),
        display_name: "me".into(),
        phone: None,
        avatar_url: None,
    };
    let _ = state.apply(ClientEvent::LoggedIn(me));
    let _ = state.apply(ClientEvent::ConversationsLoaded(chats));
    state
}

fn hide(state: &mut State, ids: &[&str]) {
    let ids = ids.iter().map(|id| ConvId::new(*id)).collect();
    let _ = state.apply(ClientEvent::List(ListEvent::HiddenSet(ids)));
}

fn names(chats: &[HomeChat]) -> Vec<&str> {
    chats.iter().map(|c| c.conv.as_str()).collect()
}

#[test]
fn hidden_and_muted_chats_stay_off_the_home_screen() {
    let mut state = state(vec![
        chat("old", 1, 1),
        chat("secret", 5, 9),
        chat("muted", 2, 5),
        chat("read", 0, 7),
    ]);
    let mut mutes = MuteList::default();
    mutes.mute("muted", i64::MAX);
    // The hidden ones are not known yet: nothing is named.
    let before = home(&state, &mutes, 0, false);
    assert!(before.pending && before.recent.is_empty() && before.total == 0);
    assert!(!home(&state, &mutes, 0, true).pending);
    hide(&mut state, &["secret"]);
    let shown = home(&state, &mutes, 0, false);
    assert_eq!(shown.total, 1);
    assert_eq!(shown.account, "me");
    assert_eq!(shown.hidden, [ConvId::new("secret")]);
    assert_eq!(names(&shown.chats), ["read", "muted", "old"]);
    assert_eq!(names(&shown.recent), ["read", "muted", "old"]);
    // A muted chat is listed without a count.
    let counts: Vec<u32> = shown.chats.iter().map(|c| c.unread).collect();
    assert_eq!(counts, [0, 0, 1]);
}

#[test]
fn an_app_passcode_keeps_every_name_in() {
    let mut state = state(vec![chat("a", 3, 1)]);
    hide(&mut state, &[]);
    let locked = home(&state, &MuteList::default(), 0, true);
    assert!(locked.locked);
    assert_eq!(locked.total, 3);
    assert!(locked.chats.is_empty() && locked.recent.is_empty());
    // Before the stored session is restored nothing is known, so nothing is taken away.
    assert!(home(&State::default(), &MuteList::default(), 0, false).pending);
}

#[test]
fn only_chats_hidden_since_the_last_time_are_taken_down() {
    let home = |hidden: &[&str]| Home {
        hidden: hidden.iter().map(|c| ConvId::new(*c)).collect(),
        ..Home::default()
    };
    let now = home(&["a", "b"]);
    assert_eq!(newly_hidden(None, &now), ["a", "b"]);
    assert_eq!(newly_hidden(Some(&home(&["a"])), &now), ["b"]);
    assert!(newly_hidden(Some(&now), &now).is_empty());
}

fn said(state: &mut State, conv: &str, text: &str) {
    let mut chats: Vec<Conversation> = state.conversations().cloned().collect();
    for c in &mut chats {
        if c.id.as_str() == conv {
            c.last_message = Some(zalor_model::Preview {
                sender: UserId::new(conv),
                text: text.into(),
                ts: c.last_activity,
            });
        }
    }
    let _ = state.apply(ClientEvent::ConversationsLoaded(chats));
}

/// Everything asked for, with a passcode, a hidden chat and unknown hidden chats.
#[test]
fn nothing_of_a_locked_or_hidden_chat_is_published_however_it_is_asked_for() {
    let mut state = state(vec![chat("a", 3, 2), chat("secret", 4, 9)]);
    said(&mut state, "a", "plain words");
    said(&mut state, "secret", "secret words");
    let placed = ["a".to_owned(), "secret".to_owned(), "gone".to_owned()];
    let ask = Ask {
        placed: &placed,
        message_text: true,
    };
    let mutes = MuteList::default();
    let unknown = home_with(&state, &mutes, 0, false, ask);
    assert!(unknown.pending && !unknown.counted);
    assert!(unknown.chats.is_empty() && unknown.recent.is_empty() && unknown.placed.is_empty());

    hide(&mut state, &["secret"]);
    let shown = home_with(&state, &mutes, 0, false, ask);
    assert_eq!(names(&shown.chats), ["a"]);
    assert_eq!(names(&shown.recent), ["a"]);
    assert_eq!(names(&shown.placed), ["a"]);
    assert_eq!(shown.total, 3);
    assert_eq!(shown.chats[0].text.as_deref(), Some("plain words"));
    assert!(shown.recent[0].text.is_none() && shown.placed[0].text.is_none());

    let locked = home_with(&state, &mutes, 0, true, ask);
    assert!(locked.chats.is_empty() && locked.recent.is_empty() && locked.placed.is_empty());
    assert_eq!(locked.total, 3);
}

#[test]
fn message_text_is_off_unless_asked_and_cut() {
    let mut state = state(vec![chat("a", 1, 1)]);
    said(&mut state, "a", &"x".repeat(200));
    hide(&mut state, &[]);
    let mutes = MuteList::default();
    assert!(home(&state, &mutes, 0, false).chats[0].text.is_none());
    let asked = Ask {
        message_text: true,
        ..Ask::default()
    };
    let text = home_with(&state, &mutes, 0, false, asked).chats[0]
        .text
        .clone()
        .unwrap();
    assert_eq!(text.chars().count(), 81);
}

#[test]
fn the_widget_list_is_bounded_and_skips_strangers() {
    let mut chats: Vec<Conversation> = (0..40).map(|i| chat(&format!("c{i}"), 1, i)).collect();
    chats[39].stranger = true;
    let mut state = state(chats);
    hide(&mut state, &[]);
    let shown = home(&state, &MuteList::default(), 0, false);
    assert_eq!(shown.chats.len(), WIDGET_CHATS);
    assert_eq!(shown.chats[0].conv.as_str(), "c38");
    assert_eq!(shown.recent.len(), HOME_CHATS);
}

#[test]
fn only_a_nameable_chat_is_pinned_from_the_app() {
    let mut state = state(vec![chat("a", 0, 1), chat("secret", 0, 2)]);
    let a = ConvId::new("a");
    assert!(pinnable(&state, &a, false).is_none());
    hide(&mut state, &["secret"]);
    assert!(pinnable(&state, &a, false).is_some());
    assert!(pinnable(&state, &a, true).is_none());
    assert!(pinnable(&state, &ConvId::new("secret"), false).is_none());
    assert!(pinnable(&state, &ConvId::new("gone"), false).is_none());
}

#[test]
fn an_unknown_count_is_not_a_zero() {
    let mut home = Home {
        signed_in: true,
        ..Home::default()
    };
    assert_eq!(headline(&home), t("home.open_to_refresh"));
    home.counted = true;
    assert_eq!(headline(&home), t("home.none"));
    assert_eq!(headline(&Home::default()), t("home.signed_out"));
}

#[test]
fn shortcut_links_only_open_places_and_questions() {
    let call = |conv: &str, video| {
        Some(LaunchIntent::Home(Action::Call {
            conv: ConvId::new(conv),
            video,
        }))
    };
    assert_eq!(shortcut_link("zalor://call/g:12"), call("g:12", false));
    assert_eq!(shortcut_link("zalor://video/345"), call("345", true));
    assert_eq!(
        shortcut_link("zalor://search"),
        Some(LaunchIntent::NewMessage)
    );
    assert_eq!(
        shortcut_link("zalor://documents"),
        Some(LaunchIntent::Home(Action::MyDocuments))
    );
    assert_eq!(
        shortcut_link("zalor://scan"),
        Some(LaunchIntent::Home(Action::ScanQr))
    );
    let long = format!("zalor://call/{}", "1".repeat(65));
    for refused in [
        "zalor://call/",
        "zalor://call/a/b",
        "zalor://call/a?x=1",
        "zalor://sms/1",
        "zalo://call/1",
        "zalor://mute",
        long.as_str(),
    ] {
        assert!(shortcut_link(refused).is_none(), "{refused}");
    }
}

#[test]
fn the_tile_mute_holds_messages_but_not_reminders() {
    let mut notice = MessageNotice {
        conv: ConvId::new("a"),
        conv_name: String::new(),
        group: false,
        sender_name: String::new(),
        preview: String::new(),
        ts: Timestamp::from_millis(0),
        request: false,
        mention: false,
        everyone: false,
        reminder: false,
        avatar_url: None,
        private: false,
        kind: NoticeKind::Message,
        msg: None,
        expires_ms: None,
    };
    assert!(holds(10, &notice, 5));
    assert!(!holds(10, &notice, 10));
    assert!(!holds(0, &notice, 5));
    notice.reminder = true;
    assert!(!holds(10, &notice, 5));
}

#[test]
fn the_call_question_fits() {
    let mut chat = chat("u:1", 0, 1);
    chat.name = "Nguyễn Thị Minh Khai ở lớp mười hai".into();
    let mut state = state(vec![chat]);
    hide(&mut state, &[]);
    crate::responsive_tests::fits_a_finger("home call", |ui| {
        ask_call(ui.ctx(), &state, ConvId::new("u:1"), true);
        assert!(show_call_ask(ui.ctx(), &state).is_none());
    });
}

/// The question is dropped for a chat hidden after the tap, and for another account's.
#[test]
fn a_hidden_chat_is_never_asked_about() {
    let ctx = egui::Context::default();
    let mut state = state(vec![chat("u:1", 0, 1)]);
    // Whether it is hidden is not known yet: the question waits.
    ask_call(&ctx, &state, ConvId::new("u:1"), false);
    assert!(show_call_ask(&ctx, &state).is_none());
    hide(&mut state, &["u:1"]);
    assert!(show_call_ask(&ctx, &state).is_none());
    hide(&mut state, &[]);
    // Dropped: it does not come back when the chat is shown again.
    let mut drawn = false;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        assert!(show_call_ask(ui.ctx(), &state).is_none());
        drawn = !crate::modal::drawn(ui.ctx()).is_empty();
    });
    output.textures_delta.clear();
    assert!(!drawn);
}
