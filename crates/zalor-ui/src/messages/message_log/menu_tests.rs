//! No menu lists an entry twice.

use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, Conversation, ConversationKind,
    IncomingMessage, MsgId, Reactions, State, Timestamp, UserId,
};

use zalor_model::{ConvId, Message, MessageBody};

use super::menu::menu_items;

fn state() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state.apply(ClientEvent::ConversationsLoaded(vec![
        Conversation::new(
            ConvId::new("g:1"),
            ConversationKind::Group { member_count: 3 },
            "Group",
        ),
        Conversation::new(
            ConvId::new("u:2"),
            ConversationKind::Direct {
                peer: UserId::new("2"),
            },
            "Two",
        ),
    ]));
    let attachment = |kind, name: &str| {
        MessageBody::Attachment(Attachment {
            kind,
            url: Some(format!("https://f.zadn.vn/{name}")),
            name: name.to_owned(),
            ..Attachment::default()
        })
    };
    let bodies = [
        MessageBody::Text("see https://example.com".into()),
        attachment(
            AttachmentKind::Image {
                width: 8,
                height: 8,
            },
            "a.jpg",
        ),
        attachment(
            AttachmentKind::Video {
                width: 8,
                height: 8,
            },
            "a.mp4",
        ),
        attachment(AttachmentKind::Voice, "a.m4a"),
        attachment(AttachmentKind::File, "a.pdf"),
        attachment(
            AttachmentKind::Gif {
                width: 8,
                height: 8,
            },
            "a.gif",
        ),
    ];
    for conv in ["g:1", "u:2"] {
        state.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new(conv),
            messages: bodies
                .iter()
                .zip(1..)
                .map(|(body, n)| IncomingMessage {
                    server_id: MsgId::new(format!("{conv}-{n}")),
                    local_id: None,
                    sender: UserId::new(if n % 2 == 0 { "me" } else { "2" }),
                    ts: Timestamp(1_700_000_000_000 + n),
                    body: body.clone(),
                    reactions: Reactions::default(),
                })
                .collect(),
            has_older: false,
        });
    }
    state
}

/// The words of every button of the message's menu.
fn entries(state: &State, conv: &ConvId, m: &Message) -> Vec<String> {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    ctx.enable_accesskit();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(400.0, 4000.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        menu_items(ui, state, conv, m, false, false, &mut Vec::new());
    });
    out.textures_delta.clear();
    out.platform_output
        .accesskit_update
        .expect("a tree")
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect()
}

#[test]
fn no_entry_stands_twice_in_a_messages_menu() {
    let state = state();
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::with_lang(lang, || {
            for conv in ["g:1", "u:2"] {
                let conv = ConvId::new(conv);
                for m in state.messages(&conv).expect("loaded").iter() {
                    let mut seen = entries(&state, &conv, m);
                    assert!(seen.len() > 3, "{seen:?}");
                    seen.sort();
                    let twice = seen.windows(2).find(|w| w[0] == w[1]);
                    assert!(twice.is_none(), "{twice:?} in {seen:?}");
                }
            }
        });
    }
}

/// The chat row's menu, in both languages.
#[test]
fn no_entry_stands_twice_in_a_chat_rows_menu() {
    use crate::chat_list_menu::MenuItem;
    let state = state();
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::with_lang(lang, || {
            for conv in ["g:1", "u:2"] {
                let entries: Vec<_> =
                    crate::chat_list_menu::menu_items(&state, &ConvId::new(conv), false)
                        .into_iter()
                        .filter(|item| *item != MenuItem::Separator)
                        .collect();
                assert!(entries.len() > 3);
                for (n, item) in entries.iter().enumerate() {
                    assert!(!entries[n + 1..].contains(item), "{conv}: {item:?}");
                }
            }
        });
    }
}

/// The menu of each kind of message, at every size: nothing cut off, faint or overlapping.
#[test]
fn every_messages_menu_fits() {
    let state = state();
    for conv in ["g:1", "u:2"] {
        let conv = ConvId::new(conv);
        let count = state.messages(&conv).expect("messages").iter().count();
        crate::menu_check::menus_fit("message menu", count.min(4), || {
            let (state, conv) = (&state, conv.clone());
            move |ui: &mut egui::Ui| {
                let messages = state.messages(&conv).expect("messages").iter();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (n, message) in messages.enumerate() {
                        let label = format!("m{n}");
                        let button = crate::components::button::Button::secondary(&label);
                        let response = button.show(ui);
                        egui::Popup::menu(&response).show(|ui| {
                            crate::components::menu_body(ui, |ui| {
                                let mut actions = Vec::new();
                                super::menu::menu_items(
                                    ui,
                                    state,
                                    &conv,
                                    message,
                                    false,
                                    true,
                                    &mut actions,
                                );
                            });
                        });
                    }
                });
            }
        });
    }
}
