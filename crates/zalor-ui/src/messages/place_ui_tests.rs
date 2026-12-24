use super::*;
use zalor_model::{
    Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, Live, MsgId, UserId,
};

fn place(lat: &str, lng: &str) -> Location {
    Location {
        lat: lat.into(),
        lng: lng.into(),
        label: "Ho Guom".into(),
        address: "Hoan Kiem, Ha Noi".into(),
        ..Location::default()
    }
}

#[test]
fn a_card_says_the_address_and_the_numbers_and_offers_the_place() {
    let (body, footer) = card_text(&place("21.028511", "105.852"), "Lan");
    assert_eq!(body, "Hoan Kiem, Ha Noi\n21.028511, 105.852");
    assert_eq!(footer, t("place.view"));
    let (body, footer) = card_text(&place("NaN", "105"), "Lan");
    assert!(body.ends_with(t("place.unreadable")));
    assert_eq!(footer, "");
}

#[test]
fn a_live_card_says_who_and_whether_it_ended() {
    let mut live = place("21", "105");
    live.live = Some(Live::default());
    assert_eq!(title(&live), t("place.live"));
    let (body, _) = card_text(&live, "Lan");
    assert!(body.contains("Lan") && body.contains(t("place.follow")));
    live.live = Some(Live {
        ended_at: Some(Timestamp(1_000)),
        update_of: None,
    });
    let (body, _) = card_text(&live, "Lan");
    assert!(!body.contains(t("place.follow")));
    assert!(body.contains(&tf("place.last", &[("at", "21, 105")])));
}

#[test]
fn map_targets_are_built_from_the_numbers_only_and_may_be_opened() {
    let at = place("21.5", "-105.25");
    for android in [false, true] {
        let (targets, _) = map_targets(&at, android);
        assert_eq!(targets.len(), if android { 1 } else { 2 });
        for (_, url) in targets {
            assert!(url.contains("21.5"), "{url}");
            assert!(!url.contains("Guom"), "{url}");
            assert!(crate::card_actions::may_open(&url), "{url}");
        }
        assert!(map_targets(&place("91", "0"), android).0.is_empty());
    }
    for url in ["geo:0,0?q=intent://x", "file:///etc/passwd", "intent://x"] {
        assert!(!crate::card_actions::may_open(url), "{url}");
    }
}

fn shared(body: Location) -> (State, ConvId) {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let conv = ConvId::new("c");
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv.clone(),
        ConversationKind::Direct {
            peer: UserId::new("lan"),
        },
        "Lan",
    )]));
    s.apply(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: incoming("1", body),
    });
    (s, conv)
}

fn incoming(id: &str, body: Location) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new("lan"),
        ts: Timestamp(1_000),
        body: MessageBody::Location(body),
        reactions: zalor_model::Reactions::default(),
    }
}

#[test]
fn the_dialog_closes_when_its_message_is_recalled_and_opens_nothing_by_itself() {
    let (mut state, conv) = shared(place("21", "105"));
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let uid = state.messages(&conv).unwrap().iter().next().unwrap().uid;
    request(&ctx, uid);
    let other = ConvId::new("another window's");
    assert!(PlaceDialog::wanted(&ctx, &state, &other).is_none());
    let mut dialog = PlaceDialog::wanted(&ctx, &state, &conv).expect("asked for");
    let mut frame = |state: &State| {
        let mut done = false;
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
            done = dialog.show(&ctx, state, &conv);
        });
        let opened = out
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::OpenUrl(_)));
        assert!(!opened, "a map opens only from its button");
        out.textures_delta.clear();
        done
    };
    assert!(!frame(&state));
    state.apply(ClientEvent::MessageRecalled {
        conv: conv.clone(),
        msg: MsgId::new("1"),
    });
    assert!(frame(&state));
}

#[test]
fn a_notification_never_says_where() {
    let (state, conv) = shared(place("21.028511", "105.852"));
    let mut live = place("21.028511", "105.852");
    live.live = Some(Live::default());
    let mut end = place("21.028511", "105.852");
    end.live = Some(Live {
        ended_at: None,
        update_of: Some(MsgId::new("1")),
    });
    let check = |body| crate::shell::PendingNotice::check(&state, &conv, &incoming("2", body));
    for (body, key) in [
        (place("21.028511", "105.852"), "notify.location"),
        (live, "notify.live_location"),
    ] {
        let preview = check(body).expect("a notice").finish(&state).preview;
        assert_eq!(preview, t(key));
    }
    assert!(check(end).is_none());
}

#[test]
fn a_live_location_is_not_forwarded_and_the_address_is_searched() {
    let mut live = place("21", "105");
    live.live = Some(Live::default());
    assert!(!zalor_model::forwardable(&MessageBody::Location(live)));
    let body = MessageBody::Location(place("21", "105"));
    assert!(zalor_model::forwardable(&body));
    let text = zalor_model::search::searchable_text(&body).unwrap();
    assert!(text.contains("Ho Guom") && text.contains("Hoan Kiem"));
}
