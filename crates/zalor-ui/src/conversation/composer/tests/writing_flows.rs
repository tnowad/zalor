//! The writing tools in the composer: nothing acts while a word is composed; lists, offers,
//! own quick messages, the question before `@All` and sending later.

use zalor_model::writing::{LocalQuick, WritingData, WritingOp};
use zalor_model::{Command, Timestamp};

use super::*;
use crate::conversation::composer::writing::Tool;

fn rig() -> Rig {
    let mut rig = Rig::new();
    rig.state
        .apply(ClientEvent::WritingLoaded(Box::new(WritingData {
            quick: vec![LocalQuick {
                id: 1,
                folder: "Việc".into(),
                keyword: "hop".into(),
                text: "Họp ngày {date} nhé {name}".into(),
            }],
            next_id: 1,
            words: vec!["zalor".into()],
            ..WritingData::default()
        })));
    rig
}

fn shift_enter() -> Event {
    key(Key::Enter, Modifiers::SHIFT)
}

#[test]
fn nothing_is_offered_or_changed_while_a_word_is_composed() {
    let mut rig = rig();
    rig.type_text("u:2", "buon");
    rig.frame("u:2", vec![]);
    assert!(rig.composer.writing.offering(), "offered when typed");
    rig.frame("u:2", vec![preedit("ơ")]);
    assert!(!rig.composer.writing.offering(), "gone while composing");
    // Keys of the writing tools belong to the input method then.
    let out = rig.frame(
        "u:2",
        vec![
            key(Key::Semicolon, Modifiers::COMMAND),
            key(Key::Escape, Modifiers::NONE),
            shift_enter(),
        ],
    );
    assert!(sent(&out).is_none());
    assert!(
        !out.iter().any(|o| matches!(o, ComposerOutput::Writing(_))),
        "nothing kept or changed"
    );
}

#[test]
fn escape_closes_the_emoji_offers_until_the_word_changes() {
    let mut rig = rig();
    rig.type_text("u:2", "buon");
    rig.frame("u:2", vec![]);
    rig.frame("u:2", vec![key(Key::Escape, Modifiers::NONE)]);
    rig.frame("u:2", vec![]);
    assert!(!rig.composer.writing.offering());
    assert_eq!(rig.text("u:2"), "buon");
    rig.type_text("u:2", " ngu");
    rig.frame("u:2", vec![]);
    assert!(rig.composer.writing.offering(), "another word");
}

#[test]
fn a_typed_list_goes_on_and_an_empty_item_ends_it() {
    let mut rig = rig();
    rig.type_text("u:2", "1. a");
    rig.frame("u:2", vec![shift_enter()]);
    rig.frame("u:2", vec![]);
    assert_eq!(rig.text("u:2"), "1. a\n2. ");
    rig.frame("u:2", vec![shift_enter()]);
    rig.frame("u:2", vec![]);
    assert_eq!(rig.text("u:2"), "1. a\n");
}

#[test]
fn pasted_text_is_tidied() {
    let mut rig = rig();
    rig.frame("u:2", vec![]);
    rig.frame(
        "u:2",
        vec![Event::Paste("a\u{a0}b\r\n\r\n\r\n\r\nc".into())],
    );
    assert_eq!(rig.text("u:2"), "a b\n\nc");
}

#[test]
fn an_own_quick_message_is_picked_with_slash_and_filled() {
    let mut rig = rig();
    rig.type_text("u:2", "/hop");
    rig.frame("u:2", vec![key(Key::Enter, Modifiers::NONE)]);
    let text = rig.text("u:2");
    assert!(
        text.starts_with("Họp ngày ") && text.ends_with(" nhé Bình"),
        "{text}"
    );
    assert!(!text.contains('{'), "{text}");
}

#[test]
fn mentioning_everybody_in_a_large_group_asks_first() {
    let mut rig = rig();
    rig.state
        .apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("g:1"),
            ConversationKind::Group { member_count: 50 },
            "Nhóm",
        )]));
    let conv = ConvId::new("g:1");
    let mut draft = Draft::default();
    draft.insert_mention(0..0, "All", zalor_model::Mention::ALL_UID, MentionKind::All);
    rig.composer.drafts.insert(conv.clone(), draft);
    rig.frame("g:1", vec![]);
    let out = rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(sent(&out).is_none(), "asked first");
    assert!(!rig.text("g:1").is_empty(), "the draft stays");
}

#[test]
fn sending_later_is_only_offered_for_text() {
    let mut rig = rig();
    rig.type_text("u:2", "mai nhé");
    let conv = ConvId::new("u:2");
    let draft = &rig.composer.drafts[&conv];
    rig.composer
        .writing
        .run(Tool::Later, &rig.state, &conv, draft);
    let out = rig.frame("u:2", vec![]);
    assert!(sent(&out).is_none());
    let commands = rig.state.writing_op(
        WritingOp::Plan {
            conv,
            text: RichText::plain("mai nhé"),
            quote: None,
            at: 10,
        },
        Timestamp(0),
    );
    assert!(matches!(commands[..], [Command::SaveWriting { .. }]));
}

/// With `ZALOR_SNAPSHOT_DIR` set, pictures of the input with its marks and offers, the large
/// editor, the planned list and the own quick messages.
#[test]
fn snapshot_writing_tools() {
    for (name, tool) in [
        ("writing-input", None),
        ("writing-editor", Some(Tool::Editor)),
        ("writing-planned", Some(Tool::Planned)),
        ("writing-library", Some(Tool::Library)),
        ("writing-later", Some(Tool::Later)),
        ("writing-spelling", Some(Tool::Spelling)),
    ] {
        let mut rig = rig();
        let conv = ConvId::new("u:2");
        rig.state.writing_op(
            WritingOp::Plan {
                conv: conv.clone(),
                text: RichText::plain("Chúc mừng sinh nhật bạn nhé, chiều nay mình qua"),
                quote: None,
                at: 4_102_444_800_000,
            },
            Timestamp(0),
        );
        let text = "Danh sách:\n- tiềt học ngàiy mai\n- mang theo áo mưa\nmình buồn ngủ";
        let mut composer = Composer::default();
        let state = &rig.state;
        crate::ui_tests::snapshot_tests::look_at(name, &|_, _| Vec::new(), &mut |ui| {
            // A new context for each size: start over.
            if ui.ctx().cumulative_frame_nr() == 0 {
                composer = Composer::default();
                composer.type_text(&conv, text);
                if let Some(tool) = tool {
                    let draft = composer.drafts.entry(conv.clone()).or_default();
                    composer.writing.run(tool, state, &conv, draft);
                }
            }
            ui.ctx().memory_mut(|m| {
                if m.focused().is_none() {
                    m.request_focus(input_id());
                }
            });
            egui::Panel::bottom("writing-snapshot-composer").show(ui, |ui| {
                composer.show(ui, state, &conv);
            });
        });
    }
}

#[test]
fn the_writing_windows_fit_a_finger() {
    for (name, tool) in [
        ("writing editor", Tool::Editor),
        ("planned messages", Tool::Planned),
        ("own quick messages", Tool::Library),
        ("send later", Tool::Later),
        ("spelling", Tool::Spelling),
    ] {
        let mut rig = rig();
        let conv = ConvId::new("u:2");
        rig.state.writing_op(
            WritingOp::Plan {
                conv: conv.clone(),
                text: RichText::plain("Chúc mừng sinh nhật"),
                quote: None,
                at: 4_102_444_800_000,
            },
            Timestamp(0),
        );
        let mut composer = Composer::default();
        let state = &rig.state;
        crate::ui_tests::responsive_tests::fits_a_finger(name, |ui| {
            if ui.ctx().cumulative_frame_nr() == 0 {
                composer = Composer::default();
                composer.type_text(&conv, "mai nhé");
                let draft = composer.drafts.entry(conv.clone()).or_default();
                composer.writing.run(tool, state, &conv, draft);
            }
            let mut ops = Vec::new();
            composer.writing.windows(
                ui.ctx(),
                state,
                &conv,
                composer.drafts.entry(conv.clone()).or_default(),
                Timestamp(0),
                &mut ops,
            );
        });
    }
}

#[test]
fn a_held_enter_does_not_answer_the_question_about_everybody() {
    let mut rig = rig();
    rig.state
        .apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("g:1"),
            ConversationKind::Group { member_count: 50 },
            "Nhóm",
        )]));
    let conv = ConvId::new("g:1");
    let mut draft = Draft::default();
    draft.insert_mention(0..0, "All", zalor_model::Mention::ALL_UID, MentionKind::All);
    rig.composer.drafts.insert(conv, draft);
    rig.frame("g:1", vec![]);
    rig.frame("g:1", vec![key(Key::Enter, Modifiers::NONE)]);
    for repeat in [true, true, false] {
        let mut enter = key(Key::Enter, Modifiers::NONE);
        if let Event::Key { repeat: r, .. } = &mut enter {
            *r = repeat;
        }
        let out = rig.frame("g:1", vec![enter]);
        if repeat {
            assert!(sent(&out).is_none(), "a held key");
        }
    }
}

#[test]
fn the_question_before_mentioning_everybody_fits_a_finger() {
    crate::ui_tests::responsive_tests::fits_a_finger("ask before @All", |ui| {
        crate::writing::panel::ask_mention_all(ui.ctx(), 200);
    });
}

/// The height of the composer in its panel, settled, with `text` in the input.
fn composer_height(text: &str) -> f32 {
    let rig = rig();
    let conv = ConvId::new("u:2");
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let mut composer = Composer::default();
    composer.type_text(&conv, text);
    let mut height = 0.0;
    for _ in 0..8 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            let panel = egui::Panel::bottom("grows").show(ui, |ui| {
                composer.show(ui, &rig.state, &conv);
            });
            height = panel.response.rect.height();
        });
        output.textures_delta.clear();
    }
    height
}

#[test]
fn the_input_grows_with_the_draft_and_only_as_far() {
    let [one, four, many] = ["một", "một\nhai\nba\nbốn", &"x\n".repeat(40)].map(composer_height);
    eprintln!("heights {one} {four} {many}");
    assert!(four > one + 40.0, "{one} {four}");
    assert!(
        four - one < 70.0,
        "three more lines, not more: {one} {four}"
    );
    assert!(many < 300.0, "{many}");
}

fn commit(text: &str) -> Event {
    Event::Ime(egui::ImeEvent::Commit(text.into()))
}

/// Telex, VNI, ibus, fcitx and Android keyboards may hand over the word and the Enter that
/// ended it in one frame.
#[test]
fn the_enter_that_ends_a_composition_never_sends() {
    let enter = || key(Key::Enter, Modifiers::NONE);
    for events in [
        vec![commit("chào"), enter()],
        vec![preedit("chào"), enter()],
        vec![preedit(""), commit("chào"), enter()],
    ] {
        let mut rig = rig();
        rig.type_text("u:2", "xin ");
        let out = rig.frame("u:2", events.clone());
        assert!(sent(&out).is_none(), "{events:?}");
        rig.frame("u:2", vec![]);
    }
    // The next Enter is the person's.
    let mut rig = rig();
    rig.type_text("u:2", "xin ");
    rig.frame("u:2", vec![preedit("chào")]);
    rig.frame("u:2", vec![commit("chào")]);
    let out = rig.frame("u:2", vec![enter()]);
    assert!(sent(&out).is_some());
}

#[test]
fn no_list_goes_on_while_a_word_is_composed() {
    let mut rig = rig();
    rig.type_text("u:2", "1. a");
    rig.frame("u:2", vec![preedit("ơ")]);
    rig.frame("u:2", vec![shift_enter()]);
    assert!(!rig.text("u:2").contains("2."), "{}", rig.text("u:2"));
}
