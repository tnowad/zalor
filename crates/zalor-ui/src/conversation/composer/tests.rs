//! Headless composer tests: typing, Enter and Shift+Enter, IME composition, mentions, format
//! shortcuts, drafts per conversation and pasted images.

use egui::{Event, ImeEvent, Key, Modifiers, RawInput};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, GroupMembers, MentionKind,
    Profile, State, StyleKind, UserId,
};

use super::*;
use crate::responsive_tests::{SYSTEMS, command};

struct Rig {
    ctx: egui::Context,
    composer: Composer,
    state: State,
}

impl Rig {
    fn on(os: egui::os::OperatingSystem) -> Self {
        let rig = Self::new();
        rig.ctx.set_os(os);
        rig
    }

    fn new() -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        state.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("g:1"),
                ConversationKind::Group { member_count: 3 },
                "Nhóm",
            ),
            Conversation::new(
                ConvId::new("u:2"),
                ConversationKind::Direct {
                    peer: UserId::new("2"),
                },
                "Bình",
            ),
        ]));
        state.apply(ClientEvent::GroupMembersLoaded {
            conv: ConvId::new("g:1"),
            members: GroupMembers {
                members: vec![UserId::new("me"), UserId::new("7"), UserId::new("8")],
                admins: vec![],
                owner: Some(UserId::new("7")),
            },
            profiles: vec![
                Profile {
                    user_id: UserId::new("7"),
                    display_name: "Nguyễn Văn Ánh".into(),
                    avatar_url: None,
                },
                Profile {
                    user_id: UserId::new("8"),
                    display_name: "Trần Bình".into(),
                    avatar_url: None,
                },
            ],
        });
        let rig = Self {
            ctx,
            composer: Composer::default(),
            state,
        };
        rig.ctx.memory_mut(|m| m.request_focus(input_id()));
        rig
    }

    /// Runs one frame of the composer for `conv` with `events`; returns its non-request output
    /// (without the link preview's notices, see [`Rig::frame_with_links`]).
    fn frame(&mut self, conv: &str, events: Vec<Event>) -> Vec<ComposerOutput> {
        let mut out = self.frame_with_links(conv, events);
        out.retain(|o| !matches!(o, ComposerOutput::LinkText { .. }));
        out
    }

    fn frame_with_links(&mut self, conv: &str, events: Vec<Event>) -> Vec<ComposerOutput> {
        let conv = ConvId::new(conv);
        let input = RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..RawInput::default()
        };
        let mut out = Vec::new();
        let mut full = self.ctx.run_ui(input, |ui| {
            out = self.composer.show(ui, &self.state, &conv);
        });
        full.textures_delta.clear();
        out.retain(|o| !matches!(o, ComposerOutput::Request(_)));
        out
    }

    fn text(&self, conv: &str) -> String {
        self.composer
            .drafts
            .get(&ConvId::new(conv))
            .map(|d| d.text.clone())
            .unwrap_or_default()
    }

    fn type_text(&mut self, conv: &str, s: &str) {
        // One frame to settle focus, then the text.
        self.frame(conv, vec![]);
        for c in s.chars() {
            self.frame(conv, vec![Event::Text(c.to_string())]);
        }
    }
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn sent(out: &[ComposerOutput]) -> Option<(&RichText, &Option<Quote>)> {
    out.iter().find_map(|o| match o {
        ComposerOutput::Send { text, quote } => Some((text, quote)),
        _ => None,
    })
}

#[test]
fn enter_sends_and_shift_enter_adds_a_line() {
    for os in SYSTEMS {
        let mut rig = Rig::on(os);
        rig.type_text("u:2", "xin");
        let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::SHIFT)]);
        assert!(sent(&out).is_none());
        rig.type_text("u:2", "chào");
        assert_eq!(rig.text("u:2"), "xin\nchào");
        let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
        let (text, quote) = sent(&out).expect("sent");
        assert_eq!(text.text, "xin\nchào");
        assert!(text.is_plain());
        assert!(quote.is_none());
        assert_eq!(rig.text("u:2"), "", "the draft is cleared");
        // Enter on an empty draft sends nothing.
        let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(sent(&out).is_none());
    }
}

#[test]
fn with_enter_sends_off_enter_adds_a_line_and_ctrl_enter_sends() {
    for os in SYSTEMS {
        let mut rig = Rig::on(os);
        crate::chat_prefs::set(
            &rig.ctx,
            crate::ChatPrefs {
                enter_sends: false,
                ..crate::ChatPrefs::default()
            },
        );
        rig.type_text("u:2", "xin");
        let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(sent(&out).is_none());
        rig.type_text("u:2", "chào");
        assert_eq!(rig.text("u:2"), "xin\nchào");
        let out = rig.frame("u:2", vec![key(Key::Enter, command(os))]);
        assert_eq!(sent(&out).expect("sent").0.text, "xin\nchào");
    }
}

fn preedit(t: &str) -> Event {
    Event::Ime(ImeEvent::Preedit {
        text: t.into(),
        active_range_chars: None,
    })
}

#[test]
fn ime_composition_commits_into_the_draft() {
    let mut rig = Rig::new();
    rig.type_text("u:2", "Vi");
    rig.frame("u:2", vec![preedit("ê")]);
    rig.frame("u:2", vec![preedit("ệ")]);
    rig.frame("u:2", vec![Event::Ime(ImeEvent::Commit("ệ".into()))]);
    rig.type_text("u:2", "t");
    assert_eq!(rig.text("u:2"), "Việt");
    let d = &rig.composer.drafts[&ConvId::new("u:2")];
    assert_eq!(d.styles().len(), 4, "styles follow the committed text");
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(sent(&out).unwrap().0.text, "Việt");
}

#[test]
fn enter_during_ime_composition_does_not_send() {
    let mut rig = Rig::new();
    rig.type_text("u:2", "a");
    rig.frame("u:2", vec![preedit("ơ")]);
    // Enter while the preedit is open belongs to the IME.
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(sent(&out).is_none(), "{out:?}");
}

#[test]
fn at_mention_popup_inserts_an_atomic_token() {
    let mut rig = Rig::new();
    rig.type_text("g:1", "chào @ng");
    // The popup lists Nguyễn Văn Ánh (and not @All, which does not match "ng").
    let out = rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(sent(&out).is_none(), "Enter picks the suggestion");
    assert_eq!(rig.text("g:1"), "chào @Nguyễn Văn Ánh ");
    rig.type_text("g:1", "😀");
    let out = rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    let (text, _) = sent(&out).unwrap();
    assert_eq!(text.text, "chào @Nguyễn Văn Ánh 😀");
    assert_eq!(text.mentions.len(), 1);
    let m = &text.mentions[0];
    assert_eq!(
        (m.uid.as_str(), m.pos, m.len, m.kind),
        ("7", 5, 15, MentionKind::User)
    );
}

#[test]
fn suggest_mentions_off_shows_no_popup() {
    let mut rig = Rig::new();
    set_suggest_mentions(&rig.ctx, false);
    rig.type_text("g:1", "chào @ng");
    rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(!rig.text("g:1").contains("@Nguyễn"), "{}", rig.text("g:1"));
}

#[test]
fn mention_all_and_escape() {
    let mut rig = Rig::new();
    rig.type_text("g:1", "@a");
    rig.frame("g:1", vec![key(Key::Escape, Modifiers::NONE)]);
    // Escape closed the popup: Enter now sends the text as typed.
    let out = rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(sent(&out).unwrap().0.text, "@a");
    rig.type_text("g:1", "@al");
    rig.frame("g:1", vec![key(Key::Tab, Modifiers::NONE)]);
    assert_eq!(rig.text("g:1"), "@All ");
    let out = rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    let m = &sent(&out).unwrap().0.mentions[0];
    assert_eq!(
        (m.uid.as_str(), m.pos, m.len, m.kind),
        ("-1", 0, 4, MentionKind::All)
    );
}

#[test]
fn no_mentions_in_one_to_one_chats() {
    let mut rig = Rig::new();
    rig.type_text("u:2", "@ng");
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(sent(&out).unwrap().0.text, "@ng");
}

#[test]
fn ctrl_b_styles_what_is_typed_next() {
    for os in SYSTEMS {
        let mut rig = Rig::on(os);
        rig.type_text("u:2", "a ");
        rig.frame("u:2", vec![key(Key::B, command(os))]);
        rig.type_text("u:2", "đậm");
        let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
        let (text, _) = sent(&out).unwrap();
        assert_eq!(text.styles.len(), 1);
        assert_eq!(text.styles[0].kind, StyleKind::Bold);
        assert_eq!((text.styles[0].start, text.styles[0].len), (2, 3));
    }
}

#[test]
fn drafts_are_kept_per_conversation() {
    let mut rig = Rig::new();
    rig.type_text("u:2", "một");
    rig.type_text("g:1", "hai");
    assert_eq!(rig.text("u:2"), "một");
    assert_eq!(rig.text("g:1"), "hai");
    rig.type_text("u:2", "!");
    assert_eq!(rig.text("u:2"), "một!");
}

#[test]
fn quote_goes_with_the_next_send() {
    let mut rig = Rig::new();
    let quote = Quote {
        msg: MsgId::new("100"),
        cli_msg_id: 0,
        owner: UserId::new("8"),
        ts: Timestamp(1),
        msg_type: 1,
        text: "gốc".into(),
        preview: "gốc".into(),
        partial: None,
    };
    let ctx = rig.ctx.clone();
    rig.composer
        .set_quote(&ctx, &ConvId::new("g:1"), quote.clone());
    rig.type_text("g:1", "ừ");
    let out = rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(sent(&out).unwrap().1.as_ref(), Some(&quote));
    assert!(rig.composer.drafts[&ConvId::new("g:1")].quote.is_none());
}

#[test]
fn pasted_image_becomes_a_chip_and_goes_out_on_send() {
    let mut rig = Rig::new();
    rig.frame("u:2", vec![]);
    let image = Arc::new(egui::ColorImage::filled([4, 3], egui::Color32::RED));
    rig.frame("u:2", vec![Event::PasteImage(image)]);
    assert_eq!(
        rig.composer.drafts[&ConvId::new("u:2")].attachments.len(),
        1
    );
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(sent(&out).is_none(), "no text to send");
    assert!(out.iter().any(|o| matches!(
        o,
        ComposerOutput::Action(ComposerAction::SendImages(v)) if v.len() == 1
    )));
}

#[test]
fn quick_message_slash_inserts_its_text() {
    let mut rig = Rig::new();
    rig.state.apply(ClientEvent::QuickMessagesLoaded(vec![
        zalor_model::QuickMessage {
            id: 1,
            keyword: "chao".into(),
            text: "Xin chào, mình sẽ trả lời sớm!".into(),
            media: false,
        },
    ]));
    rig.type_text("u:2", "/ch");
    rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(rig.text("u:2"), "Xin chào, mình sẽ trả lời sớm!");
}

#[test]
fn undo_restores_text_and_styles() {
    for os in SYSTEMS {
        let mut rig = Rig::on(os);
        rig.type_text("u:2", "ab cd");
        rig.frame("u:2", vec![key(Key::Z, command(os))]);
        assert_eq!(rig.text("u:2"), "ab");
        rig.frame("u:2", vec![key(Key::Y, command(os))]);
        assert_eq!(rig.text("u:2"), "ab cd");
    }
}

#[test]
fn quote_of_message_bodies() {
    let m = zalor_model::Message {
        uid: 1,
        local_id: None,
        server_id: Some(MsgId::new("5")),
        sender: UserId::new("8"),
        outgoing: false,
        ts: Timestamp(9),
        body: MessageBody::Sticker(zalor_model::Sticker {
            id: 1,
            category: 2,
            url: None,
        }),
        status: zalor_model::DeliveryStatus::Sent,
        reactions: zalor_model::Reactions::default(),
        rev: 0,
    };
    let q = quote_of(&m).unwrap();
    assert_eq!(
        (q.msg_type, q.text.as_str(), q.preview.as_str()),
        (36, "", "[Sticker]")
    );
    let pending = zalor_model::Message {
        server_id: None,
        ..m
    };
    assert!(quote_of(&pending).is_none());
}

fn suggested_rig() -> Rig {
    let mut rig = Rig::new();
    rig.state.apply(ClientEvent::SuggestKeywordsLoaded {
        keywords: vec!["hello".into()],
        max_words: 2,
    });
    rig.state.apply(ClientEvent::StickerSuggestionsLoaded {
        keyword: "hello".into(),
        stickers: vec![zalor_model::StickerInfo {
            id: 5,
            cate_id: 7,
            kind: 7,
            ..zalor_model::StickerInfo::default()
        }],
    });
    rig
}

#[test]
fn a_suggested_sticker_is_picked_with_tab_sent_with_enter_and_clears_the_input() {
    let mut rig = suggested_rig();
    rig.type_text("u:2", "hello");
    assert!(rig.frame("u:2", vec![]).is_empty(), "showing sends nothing");
    assert!(
        rig.frame("u:2", vec![key(Key::Tab, Modifiers::NONE)])
            .is_empty()
    );
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(out.len(), 1, "{out:?}");
    let ComposerOutput::Sticker(s, source) = &out[0] else {
        panic!("not a sticker: {out:?}");
    };
    assert_eq!(s.id, 5);
    assert_eq!(
        *source,
        zalor_model::StickerSource::Suggestion {
            keyword: "hello".into()
        }
    );
    assert_eq!(rig.text("u:2"), "", "PC clears the input");
}

#[test]
fn enter_without_a_pick_sends_the_text_and_escape_hides_the_suggestions() {
    let mut rig = suggested_rig();
    rig.type_text("u:2", "hello");
    rig.frame("u:2", vec![]);
    // Escape hides the strip; Tab then does not pick a sticker.
    rig.frame("u:2", vec![key(Key::Escape, Modifiers::NONE)]);
    rig.frame("u:2", vec![key(Key::Tab, Modifiers::NONE)]);
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(sent(&out).is_some(), "the text is sent: {out:?}");
    assert!(!out.iter().any(|o| matches!(o, ComposerOutput::Sticker(..))));
}

#[test]
fn typing_asks_for_suggestions_and_the_preference_turns_them_off() {
    let mut rig = suggested_rig();
    let conv = ConvId::new("u:2");
    let run = |rig: &mut Rig, text: &str| {
        let input = RawInput {
            events: vec![Event::Text(text.to_owned())],
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..RawInput::default()
        };
        let mut out = Vec::new();
        let mut full = rig.ctx.run_ui(input, |ui| {
            out = rig.composer.show(ui, &rig.state, &conv);
        });
        full.textures_delta.clear();
        out
    };
    let asks = |out: &[ComposerOutput]| {
        out.iter()
            .any(|o| matches!(o, ComposerOutput::Request(Request::SuggestStickers(_))))
    };
    run(&mut rig, "");
    run(&mut rig, "h");
    // The text edit runs after the strip looked at the text: the next frame asks.
    assert!(asks(&run(&mut rig, "")));
    // Off: no more asking.
    set_sticker_suggest(&rig.ctx, false);
    run(&mut rig, "e");
    assert!(!asks(&run(&mut rig, "")));
}

fn draft_outputs(out: &[ComposerOutput]) -> Vec<(&ConvId, Option<&str>)> {
    out.iter()
        .filter_map(|o| match o {
            ComposerOutput::Draft { conv, draft, .. } => {
                Some((conv, draft.as_ref().map(|(t, _)| t.text.as_str())))
            }
            _ => None,
        })
        .collect()
}

fn link_texts(out: &[ComposerOutput]) -> Vec<(&str, bool)> {
    out.iter()
        .filter_map(|o| match o {
            ComposerOutput::LinkText { text, pasted, .. } => Some((text.as_str(), *pasted)),
            _ => None,
        })
        .collect()
}

#[test]
fn leaving_a_conversation_hands_its_draft_to_the_model_and_sending_clears_it() {
    let mut rig = Rig::new();
    rig.type_text("u:2", "xin");
    // Still typing: nothing yet (the text must rest first).
    let out = rig.frame("u:2", vec![]);
    assert!(draft_outputs(&out).is_empty());
    // Switching to another conversation saves the one left.
    let out = rig.frame("g:1", vec![]);
    assert_eq!(
        draft_outputs(&out),
        vec![(&ConvId::new("u:2"), Some("xin"))]
    );
    // The model keeps it and lists it.
    for o in out {
        if let ComposerOutput::Draft { conv, draft, .. } = o {
            let cmd = rig
                .state
                .save_draft(&conv, draft, zalor_model::Timestamp(10));
            assert!(matches!(cmd, Some(Command::SaveDraft { .. })));
        }
    }
    assert_eq!(rig.state.draft_preview(&ConvId::new("u:2")), Some("xin"));
    // Back, then Enter: the saved draft is cleared.
    rig.frame("u:2", vec![]);
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(sent(&out).is_some());
    assert_eq!(draft_outputs(&out), vec![(&ConvId::new("u:2"), None)]);
}

#[test]
fn a_saved_draft_fills_the_input_once_the_drafts_have_loaded() {
    let mut rig = Rig::new();
    let mut rich = RichText::plain("Chào @Bình");
    rich.mentions.push(zalor_model::Mention {
        uid: "2".into(),
        pos: 5,
        len: 5,
        kind: MentionKind::User,
    });
    rig.state.apply(ClientEvent::DraftsLoaded(vec![(
        ConvId::new("u:2"),
        zalor_model::StoredDraft {
            older: None,
            text: rich,
            quote: None,
            time: zalor_model::Timestamp(3),
            images: Vec::new(),
        },
    )]));
    rig.frame("g:1", vec![]);
    assert_eq!(rig.text("g:1"), "");
    let out = rig.frame("u:2", vec![]);
    assert_eq!(rig.text("u:2"), "Chào @Bình");
    assert!(draft_outputs(&out).is_empty(), "restoring is not a change");
    assert_eq!(rig.composer.drafts[&ConvId::new("u:2")].mentions().len(), 1);
}

#[test]
fn typing_reports_each_change_to_the_link_preview() {
    let mut rig = Rig::new();
    rig.frame("u:2", vec![]);
    let out = rig.frame_with_links("u:2", vec![Event::Text("a".into())]);
    assert_eq!(link_texts(&out), [("a", false)]);
    // A frame without a change says nothing.
    assert!(link_texts(&rig.frame_with_links("u:2", vec![])).is_empty());
    // A paste is flagged: a link at its end then previews without a trailing space.
    let out = rig.frame_with_links("u:2", vec![Event::Paste(" https://a.vn/x".into())]);
    assert_eq!(link_texts(&out), [("a https://a.vn/x", true)]);
}

#[test]
fn a_reply_is_reported_with_the_text() {
    let mut rig = Rig::new();
    rig.frame("u:2", vec![]);
    let quote = Quote {
        msg: zalor_model::MsgId::new("1"),
        cli_msg_id: 0,
        owner: UserId::new("2"),
        ts: zalor_model::Timestamp(1),
        msg_type: 1,
        text: "x".into(),
        preview: "x".into(),
        partial: None,
    };
    rig.composer.set_quote(&rig.ctx, &ConvId::new("u:2"), quote);
    let out = rig.frame_with_links("u:2", vec![Event::Text("a".into())]);
    assert!(out.iter().any(|o| matches!(
        o,
        ComposerOutput::LinkText {
            has_quote: true,
            ..
        }
    )));
}

#[test]
fn the_gif_command_is_picked_from_the_at_list_and_enter_sends_the_first_result() {
    let mut rig = Rig::new();
    rig.type_text("u:2", "@gi");
    rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(rig.text("u:2"), "@gif ");
    // No result yet: Enter sends neither the command nor anything else.
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(sent(&out).is_none());
    let gif = zalor_model::GifItem {
        id: "g".into(),
        preview_url: String::new(),
        normal_url: "https://gif/n".into(),
        original_url: "https://gif/o".into(),
        width: 10,
        height: 10,
    };
    rig.state
        .apply(ClientEvent::Gif(zalor_model::GifEvent::Feed {
            keyword: None,
            offset: 0,
            items: Some(vec![gif.clone()]),
        }));
    // The list is asked for before an answer counts.
    let _ = rig.state.request_gif_trending();
    rig.state
        .apply(ClientEvent::Gif(zalor_model::GifEvent::Feed {
            keyword: None,
            offset: 0,
            items: Some(vec![gif.clone()]),
        }));
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(out.contains(&ComposerOutput::Gif(gif)), "{out:?}");
    assert!(sent(&out).is_none());
    assert_eq!(rig.text("u:2"), "");
}

#[test]
fn pasted_cells_with_a_picture_ask_which_to_paste() {
    let mut rig = Rig::new();
    rig.composer.sheet.source = Some(|| {
        Some(Arc::new(egui::ColorImage::filled(
            [4, 3],
            egui::Color32::RED,
        )))
    });
    let paste = || Event::Paste("a\tb\n1\t2".into());
    let conv = ConvId::new("u:2");
    let draft = |rig: &Rig| {
        let d = &rig.composer.drafts[&ConvId::new("u:2")];
        (d.text.clone(), d.attachments.len())
    };
    rig.frame("u:2", vec![]);
    rig.frame("u:2", vec![]);
    // Ask: nothing is inserted until the choice.
    rig.frame("u:2", vec![paste()]);
    assert_eq!(draft(&rig), (String::new(), 0));
    // The preference pastes the picture or the text without asking.
    let source = rig.composer.sheet.source;
    let mut rig = Rig::new();
    rig.composer.sheet.source = source;
    rig.frame("u:2", vec![]);
    rig.frame("u:2", vec![]);
    set_sheet_paste(&rig.ctx, crate::app_prefs::SheetPaste::Photo);
    rig.frame("u:2", vec![paste()]);
    assert_eq!(draft(&rig), (String::new(), 1));
    set_sheet_paste(&rig.ctx, crate::app_prefs::SheetPaste::Text);
    rig.frame("u:2", vec![paste()]);
    assert_eq!(rig.composer.drafts[&conv].text, "a\tb\n1\t2");
}

/// Zalo's text for everyone is `@All` in every language, and the list shows it so.
#[test]
fn mention_all_reads_and_sends_the_same_in_each_language() {
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::with_lang(lang, || {
            let mut rig = Rig::new();
            rig.type_text("g:1", "@al");
            // The list's first frame only measures it.
            rig.frame("g:1", vec![]);
            let conv = ConvId::new("g:1");
            let mut full = rig.ctx.run_ui(RawInput::default(), |ui| {
                rig.composer.show(ui, &rig.state, &conv);
            });
            full.textures_delta.clear();
            let shown: Vec<String> = full.shapes.iter().flat_map(|s| texts(&s.shape)).collect();
            assert!(shown.iter().any(|t| t == "@All"), "{lang:?}: {shown:?}");
            assert!(!shown.iter().any(|t| t == "/All"), "{lang:?}: {shown:?}");
            rig.frame("g:1", vec![key(Key::Tab, Modifiers::NONE)]);
            assert_eq!(rig.text("g:1"), "@All ");
            let out = rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
            let (text, _) = sent(&out).expect("sent");
            let m = &text.mentions[0];
            assert_eq!(
                (text.text.as_str(), m.uid.as_str(), m.pos, m.len, m.kind),
                ("@All ", "-1", 0, 4, MentionKind::All)
            );
        });
    }
}

/// The texts painted by `shape`.
fn texts(shape: &egui::Shape) -> Vec<String> {
    match shape {
        egui::Shape::Text(t) => vec![t.galley.text().to_owned()],
        egui::Shape::Vec(v) => v.iter().flat_map(texts).collect(),
        _ => Vec::new(),
    }
}

/// A draft saved when the mention read "@Tất cả" in Vietnamese keeps its text and its mention,
/// and is sent with the offsets of that text.
#[test]
fn a_draft_with_the_old_mention_all_text_still_sends_it() {
    let old = RichText {
        text: "chào @Tất cả ơi".into(),
        mentions: vec![zalor_model::Mention {
            pos: 5,
            len: 7,
            uid: "-1".into(),
            kind: MentionKind::All,
        }],
        ..RichText::default()
    };
    let back = super::draft::Draft::from_rich(&old, None).to_rich();
    assert_eq!(back.text, old.text);
    assert_eq!(back.mentions, old.mentions);
}

/// Pasted pictures and formatting alone are part of the draft that is saved.
#[test]
fn a_draft_keeps_pasted_pictures_and_style_changes() {
    let mut rig = Rig::new();
    rig.state.apply(ClientEvent::DraftsLoaded(Vec::new()));
    rig.frame("u:2", vec![]);
    let image = std::sync::Arc::new(egui::ColorImage::new([2, 1], vec![egui::Color32::RED; 2]));
    rig.frame("u:2", vec![egui::Event::PasteImage(image)]);
    let out = rig.frame("g:1", vec![]);
    let images = out
        .iter()
        .find_map(|o| match o {
            ComposerOutput::Draft { images, .. } => Some(images.clone()),
            _ => None,
        })
        .expect("saved on leaving");
    assert_eq!(images.len(), 1);
    assert_eq!((images[0].width, images[0].height), (2, 1));
    assert_eq!(&images[0].rgba[..4], &[255, 0, 0, 255]);

    // Another run: the picture comes back with the draft.
    let mut rig = Rig::new();
    rig.state.apply(ClientEvent::DraftsLoaded(vec![(
        ConvId::new("u:2"),
        zalor_model::StoredDraft {
            older: None,
            text: RichText::plain(""),
            quote: None,
            time: zalor_model::Timestamp(3),
            images,
        },
    )]));
    rig.frame("u:2", vec![]);
    let out = rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(out.iter().any(|o| matches!(
        o,
        ComposerOutput::Action(ComposerAction::SendImages(images)) if images.len() == 1
    )));
}

#[test]
fn the_format_buttons_show_over_a_selection_but_not_while_composing() {
    for os in SYSTEMS {
        let mut rig = Rig::on(os);
        rig.type_text("u:2", "xin chao");
        let bold = |rig: &mut Rig, events| {
            rig.ctx.enable_accesskit();
            let input = RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..RawInput::default()
            };
            let mut full = rig.ctx.run_ui(input, |ui| {
                rig.composer.show(ui, &rig.state, &ConvId::new("u:2"));
            });
            full.textures_delta.clear();
            let update = full.platform_output.accesskit_update.expect("a tree");
            let name = crate::i18n::t("composer.fmt_bold");
            update.nodes.iter().any(|(_, n)| n.label() == Some(name))
        };
        assert!(!bold(&mut rig, vec![]));
        let all = key(Key::A, command(os));
        rig.frame("u:2", vec![all]);
        assert!(bold(&mut rig, vec![]));
        bold(&mut rig, vec![preedit("ơ")]);
        assert!(!bold(&mut rig, vec![]), "the input method is composing");
    }
}

/// Vietnamese input composes over a `:name` the user has put away: it stays put away.
#[test]
fn a_composition_does_not_undo_escape_on_an_emoji_name() {
    let mut rig = Rig::new();
    rig.type_text("u:2", ":smil");
    let escape = key(Key::Escape, Modifiers::NONE);
    rig.frame("u:2", vec![escape]);
    let put_away = rig.composer.dismissed;
    assert!(put_away.is_some(), "the suggestions were open");
    rig.frame("u:2", vec![preedit("ê")]);
    rig.frame("u:2", vec![preedit("")]);
    rig.frame("u:2", vec![]);
    assert_eq!(rig.composer.dismissed, put_away);
}

#[test]
fn a_large_pasted_picture_gets_one_small_preview_that_goes_with_it() {
    let ctx = egui::Context::default();
    let picture = PastedImage {
        id: 1,
        image: Arc::new(egui::ColorImage::filled([4000, 100], egui::Color32::RED)),
    };
    let first = thumbnails(&ctx, &ConvId::new("u:1"), std::slice::from_ref(&picture));
    let [width, height] = first[0].1.size();
    assert!(width <= THUMBNAIL_PIXELS && height >= 1, "{width}x{height}");
    let again = thumbnails(&ctx, &ConvId::new("u:1"), std::slice::from_ref(&picture));
    assert_eq!(first[0].1.id(), again[0].1.id());
    assert!(thumbnails(&ctx, &ConvId::new("u:1"), &[]).is_empty());
}

mod typing;
mod writing_flows;

#[test]
fn a_draft_opened_late_is_offered_and_added_after_what_was_typed() {
    let mut rig = Rig::new();
    rig.state.apply(ClientEvent::DraftsLoaded(vec![]));
    rig.type_text("u:2", "new");
    let conv = ConvId::new("u:2");
    let old = zalor_model::StoredDraft {
        text: RichText::plain("old words"),
        quote: None,
        time: zalor_model::Timestamp(3),
        images: Vec::new(),
        older: None,
    };
    rig.state.apply(ClientEvent::DraftsRecovered(vec![(
        conv.clone(),
        old.clone(),
    )]));
    rig.frame("u:2", vec![]);
    assert_eq!(rig.text("u:2"), "new", "offered, not put in");
    let mut out = Vec::new();
    let c = &mut rig.composer;
    c.persist
        .take_older(&mut c.drafts, &old, &conv, &mut c.next_image, &mut out);
    assert_eq!(rig.text("u:2"), "new\nold words");
    assert_eq!(draft_outputs(&out), [(&conv, Some("new\nold words"))]);
}

#[test]
fn only_inputs_that_hold_nothing_are_let_go() {
    let mut composer = Composer::default();
    let written = ConvId::new("written");
    let sent = ConvId::new("sent");
    composer.drafts.entry(written.clone()).or_default().text = "half a sentence".into();
    composer.drafts.entry(sent.clone()).or_default();
    composer.drop_blank_drafts();
    assert!(composer.drafts.contains_key(&written));
    assert!(!composer.drafts.contains_key(&sent));
}
