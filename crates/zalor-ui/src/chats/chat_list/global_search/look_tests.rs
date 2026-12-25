//! The search results at every size, both themes and languages (`ZALOR_SNAPSHOT_DIR` writes the
//! PNGs): results by chat, filters being typed, and nothing found.

use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, ConvId, Conversation, ConversationKind,
    IncomingMessage, MessageBody, MsgId, Profile, Reactions, State, Timestamp, UserId,
};

use crate::chat_list::ChatList;

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("an"),
        display_name: "Nguyễn Văn An".into(),
        avatar_url: None,
    }]));
    s.apply(ClientEvent::ConversationsLoaded(vec![
        Conversation::new(
            ConvId::new("g"),
            ConversationKind::Group { member_count: 3 },
            "Nhóm báo cáo tuần với một cái tên rất dài",
        ),
        Conversation::new(
            ConvId::new("u"),
            ConversationKind::Direct {
                peer: UserId::new("an"),
            },
            "Nguyễn Văn An",
        ),
    ]));
    let file = MessageBody::Attachment(Attachment {
        kind: AttachmentKind::File,
        name: "bao-cao-thang-12.pdf".into(),
        ..Attachment::default()
    });
    let text = |t: &str| MessageBody::Text(t.into());
    let messages = [
        (
            "g",
            text("Gửi mọi người báo cáo tháng này nhé, xem https://a.vn/bc"),
        ),
        ("g", file),
        ("u", text("Anh đã nhận báo cáo, cảm ơn em")),
        ("u", text("bao giờ có cáo trạng")),
    ];
    for (n, (conv, body)) in messages.into_iter().enumerate() {
        s.apply(ClientEvent::MessageReceived {
            conv: ConvId::new(conv),
            message: IncomingMessage {
                server_id: MsgId::new(format!("m{n}")),
                local_id: None,
                sender: UserId::new("an"),
                ts: Timestamp(1_700_000_000_000 + i64::try_from(n).unwrap() * 60_000),
                body,
                reactions: Reactions::default(),
            },
        });
    }
    s
}

#[test]
fn the_results_draw_at_every_size() {
    let state = state();
    for (name, query) in [
        ("search-results", "báo cáo"),
        ("search-typing", "from:an type:file báo from:\"nguyen"),
        ("search-nothing", "khongcogi before:1/12/2026 is:unread"),
    ] {
        let mut list = ChatList {
            search: query.to_owned(),
            ..ChatList::default()
        };
        // Once without pictures: the checks of a frame run everywhere.
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                list.show(ui, &state);
            });
            out.textures_delta.clear();
        }
        assert_eq!(list.search, query);
        crate::responsive_tests::fits_a_finger(name, |ui| {
            // In a panel, as in the app: the list draws out to the panel's edges.
            egui::CentralPanel::default().show(ui, |ui| list.show(ui, &state));
        });
        crate::ui_tests::snapshot_tests::look_at(name, &|_, _| Vec::new(), &mut |ui| {
            let width = ui.available_width().min(360.0);
            let height = ui.available_height();
            ui.allocate_ui(egui::vec2(width, height), |ui| {
                list.show(ui, &state);
            });
        });
    }
}

#[test]
fn saved_and_recent_searches_fit_a_finger() {
    let mut state = state();
    state.save_search("từ:an loại:file báo cáo tuần với những chữ rất dài");
    state.save_search("is:unread");
    let mut list = ChatList::default();
    crate::responsive_tests::fits_a_finger("saved searches", |ui| {
        // The box has the focus: what was saved and searched is listed under it.
        list.focus_search();
        egui::CentralPanel::default().show(ui, |ui| list.show(ui, &state));
    });
}
