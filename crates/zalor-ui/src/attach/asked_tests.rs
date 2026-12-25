//! The question before pasted or dropped files are sent.

use std::path::PathBuf;

use zalor_model::{ClientEvent, ConvId, Conversation, ConversationKind, UserId};

use super::*;
use crate::responsive_tests::{fits_a_finger, signed_in_model};
use crate::snapshot_tests::look_at;

fn asked(account: &str, dropped: bool) -> (AttachUi, crate::SharedModel) {
    let (model, _commands) = signed_in_model();
    let conv = ConvId::new("u:1");
    model
        .lock()
        .state_mut()
        .apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Trần Thị Bích Ngọc, phòng kế toán tổng hợp",
        )]));
    let asked = Asked {
        account: Some(UserId::new(account)),
        conv,
        files: (0..8)
            .map(|n| PathBuf::from(format!("/nowhere/báo cáo tài chính quý {n}.xlsx")))
            .collect(),
        how: if dropped { How::Dropped } else { How::Pasted },
    };
    let ui = AttachUi {
        asked: Some(asked),
        ..AttachUi::default()
    };
    (ui, model)
}

#[test]
fn the_question_before_sending_files_fits_a_finger() {
    for dropped in [false, true] {
        let (mut attach, model) = asked("me", dropped);
        fits_a_finger("send these files", |ui| {
            attach.asked_ui(ui.ctx(), &mut model.lock());
        });
        assert!(attach.asked.is_some(), "nothing goes by itself");
    }
}

#[test]
fn the_question_does_not_outlive_the_account() {
    let (mut attach, model) = asked("someone else", false);
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        attach.asked_ui(ui.ctx(), &mut model.lock());
    });
    out.textures_delta.clear();
    assert!(attach.asked.is_none());
}

#[test]
fn look_at_the_file_question() {
    let (mut attach, model) = asked("me", true);
    let none = |_: usize, _: (f32, f32)| Vec::new();
    look_at("files", &none, &mut |ui| {
        attach.asked_ui(ui.ctx(), &mut model.lock());
    });
}

/// A file as the window drops it.
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

/// A file dropped on the window leaves only after "Send".
#[test]
fn a_dropped_file_asks_first() {
    let (model, commands) = signed_in_model();
    let mut attach = AttachUi::default();
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let conv = ConvId::new("u:1");
    let input = egui::RawInput {
        dropped_files: vec![std::sync::Arc::new(Dropped(PathBuf::from(
            "/nowhere/a.txt",
        )))],
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| attach.input(ui.ctx(), &mut model.lock(), &conv));
    out.textures_delta.clear();
    let asked = attach.asked.as_ref().expect("a question");
    assert_eq!(asked.how, How::Dropped);
    assert_eq!(asked.conv, conv);
    assert!(commands.try_recv().is_err(), "nothing was sent");
}

/// What was chosen in the system's file dialog waits behind the question.
#[test]
fn files_picked_in_a_dialog_are_asked_about_before_they_are_sent() {
    let (tx, commands) = std::sync::mpsc::channel();
    let model = crate::SharedModel::new(Box::new(tx), &crate::model::ModelOptions::default());
    model
        .lock()
        .apply(ClientEvent::LoggedIn(zalor_model::Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
    commands.try_iter().for_each(drop);
    let conv = ConvId::new("u:1");
    let file = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
    for kind in [
        PickKind::Photos,
        PickKind::Media,
        PickKind::Files,
        PickKind::Folder,
    ] {
        let mut attach = AttachUi::default();
        let (answer, rx) = std::sync::mpsc::channel();
        attach.dialogs.push((conv.clone(), kind, rx));
        answer.send(vec![file.clone()]).unwrap();
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut core = model.lock();
                attach.poll(ui.ctx(), &mut core);
                attach.asked_ui(ui.ctx(), &mut core);
            });
            out.textures_delta.clear();
        }
        assert!(attach.asked.is_some(), "{kind:?}");
        let sent: Vec<_> = commands.try_iter().collect();
        assert!(
            !sent
                .iter()
                .any(|c| matches!(c, zalor_model::Command::Attach(_))),
            "{kind:?} {sent:?}"
        );
    }
}

/// Files copied in Explorer are asked about like any other paste.
#[test]
fn files_copied_in_explorer_are_asked_about() {
    let (mut attach, model) = asked("me", false);
    attach.asked = None;
    attach.files_copied = || vec![PathBuf::from("/nowhere/báo cáo.xlsx")];
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let release = egui::Event::Key {
        key: egui::Key::V,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    let input = egui::RawInput {
        events: vec![release],
        ..egui::RawInput::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        attach.input(ui.ctx(), &mut model.lock(), &ConvId::new("u:1"));
    });
    out.textures_delta.clear();
    let asked = attach.asked.expect("a question");
    assert_eq!(asked.how, How::Pasted);
    assert_eq!(asked.files.len(), 1);
}
