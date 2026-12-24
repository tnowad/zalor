use super::*;

#[test]
fn row_geometry_matches_the_reference() {
    let rect = Rect::from_min_size(Pos2::new(0.0, 100.0), vec2(344.0, ROW_HEIGHT));
    let g = row_geometry(rect);
    assert_eq!(
        g.fill,
        Rect::from_min_max(Pos2::new(8.0, 104.0), Pos2::new(336.0, 174.0))
    );
    assert!((g.fill.height() - 70.0).abs() < 0.01);
    assert_eq!(g.avatar_center, Pos2::new(40.0, 139.0));
    assert!((g.text_left - 77.0).abs() < 0.01);
    assert!((g.right - 328.0).abs() < 0.01);
    assert!((g.line1 - 129.0).abs() < 0.01 && (g.line2 - 154.0).abs() < 0.01);
}

#[test]
fn badge_sits_at_the_right_edge() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    let mut rect = Rect::NOTHING;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let p = theme::palette(ui);
        rect = Badge::new(120).cap(badge::CAP_CHAT_LIST).muted(true).paint(
            ui.painter(),
            p,
            Pos2::new(300.0, 50.0),
        );
    });
    out.textures_delta.clear();
    assert!((rect.max.x - 300.0).abs() < 0.01);
    assert!((rect.height() - 16.0).abs() < 0.01);
    assert!(rect.width() >= 16.0);
    assert!((rect.center().y - 50.0).abs() < 0.01);
}

#[test]
fn badge_labels_cap_at_five() {
    assert_eq!(badge::label(1, badge::CAP_CHAT_LIST), "1");
    assert_eq!(badge::label(5, badge::CAP_CHAT_LIST), "5");
    assert_eq!(badge::label(6, badge::CAP_CHAT_LIST), "5+");
    assert_eq!(badge::label(100, badge::CAP_CHAT_LIST), "5+");
}

#[test]
fn preview_markers_become_icons() {
    assert_eq!(
        preview_parts("[Image]"),
        (Some(icons::IMAGE), "Photo".into())
    );
    assert_eq!(
        preview_parts("[File] báo cáo.pdf"),
        (Some(icons::FILE), "báo cáo.pdf".into())
    );
    // A call the model kept as a marker is put in the window's language.
    assert_eq!(
        preview_parts("[Call] in video 0 missed"),
        (Some(icons::PHONE), "Missed video call".into())
    );
    assert_eq!(
        preview_parts("Missed call"),
        (Some(icons::PHONE), "Missed call".into())
    );
    assert_eq!(
        preview_parts("Outgoing video call · 1:05"),
        (Some(icons::PHONE), "Outgoing video call · 1:05".into())
    );
    assert_eq!(preview_parts("xin chào"), (None, "xin chào".into()));
    assert_eq!(
        preview_parts("Missed the bus, sorry"),
        (None, "Missed the bus, sorry".into())
    );
}

/// Draws a list with every row variant (group, pinned, unread, media preview) headless.
#[test]
#[expect(clippy::too_many_lines, reason = "one list with a row of every kind")]
fn rows_draw_headless() {
    use zalor_model::{Account, ClientEvent, ConversationKind, Preview, UserId};

    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    let mut group = Conversation::new(
        ConvId::new("g"),
        ConversationKind::Group { member_count: 4 },
        "Nhóm Gia Đình",
    );
    group.unread = 120;
    group.pin_ts = Some(1);
    group.last_message = Some(Preview {
        sender: UserId::new("lan"),
        text: "[Image]".into(),
        ts: time_fmt::now(),
    });
    let mut direct = Conversation::new(
        ConvId::new("d"),
        ConversationKind::Direct {
            peer: UserId::new("an"),
        },
        "Trần Văn An",
    );
    direct.last_message = Some(Preview {
        sender: UserId::new("me"),
        text: "hẹn gặp lại".into(),
        ts: Timestamp(time_fmt::now().millis() - 3 * 86_400_000),
    });
    let mut stranger = Conversation::new(
        ConvId::new("s"),
        ConversationKind::Direct {
            peer: UserId::new("s"),
        },
        "Người lạ",
    );
    stranger.stranger = true;
    stranger.unread = 2;
    stranger.last_message = Some(Preview {
        sender: UserId::new("s"),
        text: "[Sticker]".into(),
        ts: time_fmt::now(),
    });
    let mut other = Conversation::new(
        ConvId::new("o"),
        ConversationKind::Direct {
            peer: UserId::new("o"),
        },
        "Shop",
    );
    other.tab = ChatTab::Other;
    other.marked_unread = true;
    other.last_activity = time_fmt::now();
    let mut official = Conversation::new(
        ConvId::new("oa"),
        ConversationKind::Direct {
            peer: UserId::new("oa"),
        },
        "Zalo",
    );
    official.special = zalor_model::SpecialChat::Official { verified: true };
    official.unread = 1;
    state.apply(ClientEvent::ConversationsLoaded(vec![
        group, direct, stranger, other, official,
    ]));
    assert_eq!(state.chat_list(ChatTab::Focused).len(), 4);

    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    let mut list = ChatList::default();
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        ctx.set_theme(theme);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(list.show(ui, &state), None);
        });
        out.textures_delta.clear();
    }
    for (tab, strangers) in [(ChatTab::Focused, true), (ChatTab::Other, false)] {
        list.tab = tab;
        list.folder = strangers.then_some(folder::Folder::Strangers);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            list.show(ui, &state);
        });
        out.textures_delta.clear();
    }
    list.tab = ChatTab::Focused;
    list.folder = Some(folder::Folder::MediaBox);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        list.show(ui, &state);
    });
    out.textures_delta.clear();
    assert_eq!(list.folder, Some(folder::Folder::MediaBox));
    assert_eq!(list.nth(&state, 1), Some(ConvId::new("oa")));
    list.search = "zzz".into();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        list.show(ui, &state);
    });
    out.textures_delta.clear();
}

#[test]
fn delete_all_of_a_folder_leaves_what_a_filter_hides() {
    use zalor_model::{ClientEvent, ConversationKind, State, UserId};
    let official = |id: &str, unread: u32| {
        let mut c = zalor_model::Conversation::new(
            ConvId::new(id),
            ConversationKind::Direct {
                peer: UserId::new(id),
            },
            id,
        );
        c.special = zalor_model::SpecialChat::Official { verified: true };
        c.unread = unread;
        c
    };
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(zalor_model::Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state.apply(ClientEvent::ConversationsLoaded(vec![
        official("seen", 0),
        official("new", 2),
    ]));
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    let mut list = ChatList {
        unread_only: true,
        folder: Some(folder::Folder::MediaBox),
        ..ChatList::default()
    };
    list.folder_action(
        &state,
        folder::Folder::MediaBox,
        folder::FolderAction::DeleteAll,
    );
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }
    let mut shown = Vec::new();
    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            list.select.dialogs(ui.ctx(), &state);
        });
        out.textures_delta.clear();
        shown.clear();
        for s in &out.shapes {
            texts(&s.shape, &mut shown);
        }
    }
    let want = crate::i18n::tf("select.delete_confirm", &[("n", "1")]);
    assert!(shown.contains(&want), "{shown:?}");
}
