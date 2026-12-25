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
        dropped,
        as_files: false,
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
    assert!(asked.dropped);
    assert_eq!(asked.conv, conv);
    assert!(commands.try_recv().is_err(), "nothing was sent");
}
