//! The smaller dialogs and lists under a finger, at every window size
//! ([`fits_a_finger`]). Screens with private parts test themselves.

use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, ListEvent, State, StickerPack,
    UserId,
};

use crate::responsive_tests::{fits_a_finger, signed_in_state};

fn with_packs() -> State {
    let mut state = signed_in_state();
    let packs: Vec<_> = (1..4)
        .map(|id| StickerPack {
            id,
            name: "A sticker pack with a rather long name".into(),
            icon_url: None,
            total: 24,
        })
        .collect();
    state.apply(ClientEvent::StickerStoreLoaded(packs.clone()));
    state.apply(ClientEvent::StickerPacksLoaded(packs));
    state
}

#[test]
fn the_sticker_store_fits_a_finger() {
    let state = with_packs();
    let mut store = crate::sticker_store_dialog::StickerStoreDialog::default();
    fits_a_finger("sticker store", |ui| {
        store.show(ui.ctx(), &state);
    });
    store.show_own_packs();
    fits_a_finger("own sticker packs", |ui| {
        store.show(ui.ctx(), &state);
    });
}

#[test]
fn the_attachment_dialogs_fit_a_finger() {
    use crate::attach::dialogs::{BankDialog, ContactPicker, CropDialog};
    use crate::attach::editor::EditorDialog;
    use crate::attach::store::SavedAccount;

    let mut state = signed_in_state();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let mut contacts = ContactPicker::default();
    fits_a_finger("share contact", |ui| {
        contacts.show(ui.ctx(), &state);
    });
    let account = SavedAccount {
        bin: "970436".into(),
        bank_name: "Vietcombank".into(),
        account_number: "0123456789012345678".into(),
        holder: "NGUYEN THI MINH KHAI".into(),
        is_default: false,
    };
    let mut bank = BankDialog::default();
    fits_a_finger("bank account", |ui| {
        bank.show(ui.ctx(), &state, std::slice::from_ref(&account));
    });
    let picture = image::RgbaImage::from_pixel(640, 360, image::Rgba([20, 20, 20, 255]));
    let mut crop = CropDialog::new(picture.clone());
    let mut hide = false;
    fits_a_finger("screenshot", |ui| {
        crop.show(ui.ctx(), &mut hide);
    });
    let mut editor = EditorDialog::new(picture);
    fits_a_finger("photo editor", |ui| {
        editor.show(ui.ctx(), "Done");
    });
}

#[test]
fn the_short_dialogs_fit_a_finger() {
    let state = signed_in_state();
    let recall = crate::multi_actions::Confirm::DeleteForMe(Vec::new());
    fits_a_finger("delete selected", |ui| {
        recall.show(ui.ctx());
    });
    let mut seen = crate::seen_dialog::SeenDialog::new(zalor_model::ConvId::new("g"), 1);
    fits_a_finger("seen by", |ui| {
        seen.show(ui.ctx(), &state);
    });
    fits_a_finger("hidden chats", |ui| {
        crate::hidden_chats::show(ui, &state);
    });
    let mut time = crate::group_tools::time::TimeInput::default();
    fits_a_finger("reminder time", |ui| {
        time.show(ui, "size-test");
    });
}

#[test]
fn the_group_call_and_send_to_dialogs_fit_a_finger() {
    use zalor_model::{
        CallPhase, CallUpdate, ConvId, Conversation, ConversationKind, GroupMembers, Timestamp,
    };

    let mut state = signed_in_state();
    let conv = ConvId::new("g:1");
    let members: Vec<_> = (0..20).map(|i| UserId::new(i.to_string())).collect();
    state.apply(ClientEvent::ConversationsLoaded(
        (0..20)
            .map(|i| {
                Conversation::new(
                    ConvId::new(format!("g:{i}")),
                    ConversationKind::Group { member_count: 21 },
                    "A group with a rather long name, for the narrow windows",
                )
            })
            .collect(),
    ));
    state.apply(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
        call_id: 9,
        conv: conv.clone(),
        title: "Team".into(),
        video: false,
    }));
    state.apply(ClientEvent::GroupMembersLoaded {
        conv,
        members: GroupMembers {
            members,
            ..GroupMembers::default()
        },
        profiles: Vec::new(),
    });
    state.apply(ClientEvent::CallPhase {
        call_id: 9,
        phase: CallPhase::Connected,
        at: Timestamp(1),
    });
    assert_eq!(state.group_call_candidates().len(), 20);
    let mut picker = crate::group_call_add::AddPicker::default();
    picker.open(Some(9));
    fits_a_finger("add to the call", |ui| {
        picker.show(ui.ctx(), &state);
    });

    let mut send = crate::send_to::SendToDialog::shared(crate::platform::Share {
        files: Vec::new(),
        text: Some("Shared text that goes on for a while. ".repeat(10)),
        ..Default::default()
    })
    .expect("something to send");
    fits_a_finger("send to", |ui| {
        send.show(ui.ctx(), &state);
    });
}

#[test]
fn the_busy_summary_and_maintenance_notice_fit_a_finger() {
    use zalor_model::maintenance::Maintenance;
    use zalor_model::{
        ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId, Timestamp,
        UserMode,
    };

    let (model, _commands) = crate::responsive_tests::signed_in_model();
    let mut core = model.lock();
    let state = core.state_mut();
    let conversations = (0..12)
        .map(|i| {
            Conversation::new(
                ConvId::new(format!("g:{i}")),
                ConversationKind::Group { member_count: 3 },
                "A group with a rather long name, for the narrow windows",
            )
        })
        .collect();
    state.apply(ClientEvent::ConversationsLoaded(conversations));
    assert!(state.set_user_mode(UserMode::Busy).is_some());
    for i in 0..12 {
        state.apply(ClientEvent::MessageReceived {
            conv: ConvId::new(format!("g:{i}")),
            message: IncomingMessage {
                server_id: MsgId::new(format!("m{i}")),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1),
                body: MessageBody::Text("hi".into()),
                reactions: zalor_model::Reactions::default(),
            },
        });
    }
    assert!(state.set_user_mode(UserMode::Available).is_some());
    fits_a_finger("busy summary", |ui| {
        crate::busy_ui::show(ui.ctx(), &mut core);
    });

    core.state_mut()
        .apply(ClientEvent::Maintenance(Maintenance {
            underway: true,
            ..Maintenance::default()
        }));
    let mut notice = crate::maintenance_ui::MaintenanceUi::default();
    fits_a_finger("maintenance", |ui| {
        notice.show(ui.ctx(), core.state(), Timestamp(1));
    });
}

#[test]
fn the_report_and_task_dialogs_fit_a_finger() {
    let state = signed_in_state();
    let mut reason = zalor_model::ReportReason::Other;
    let mut text = "What happened, at some length. ".repeat(8);
    fits_a_finger("report", |ui| {
        let (ctx, id) = (ui.ctx(), "report-size");
        crate::row_dialogs::report_dialog(ctx, id, &state, &mut reason, &mut text, |_| {});
    });

    let (model, _commands) = crate::responsive_tests::signed_in_model();
    let mut todo = crate::todo_ui::TodoUi::default();
    todo.open_editor(None);
    fits_a_finger("new task", |ui| {
        todo.dialogs(ui.ctx(), &mut model.lock());
    });
}

#[test]
fn sticker_pack_names_line_up_at_the_left() {
    let mut state = signed_in_state();
    let pack = |id, name: &str| StickerPack {
        id,
        name: name.into(),
        icon_url: None,
        total: 24,
    };
    let packs = vec![pack(1, "Cats"), pack(2, "A much longer pack of dogs")];
    state.apply(ClientEvent::StickerStoreLoaded(packs.clone()));
    state.apply(ClientEvent::StickerPacksLoaded(packs));
    let mut store = crate::sticker_store_dialog::StickerStoreDialog::default();
    for width in [320.0, 1280.0] {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut lefts = Vec::new();
        for _ in 0..4 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 700.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                store.show(ui.ctx(), &state);
            });
            out.textures_delta.clear();
            lefts = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().ends_with("(24)") => {
                        Some(t.pos.x + t.galley.rect.min.x)
                    }
                    _ => None,
                })
                .collect();
        }
        assert_eq!(lefts.len(), 2, "{width}");
        assert!((lefts[0] - lefts[1]).abs() < 0.5, "{width}: {lefts:?}");
    }
}

#[test]
fn the_hidden_pin_question_fits_a_finger() {
    let (commands, _sent) = std::sync::mpsc::channel();
    let model = crate::SharedModel::new(Box::new(commands), &crate::ModelOptions::default());
    let conv = ConvId::new("g");
    let mut core = model.lock();
    for event in [
        ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }),
        ClientEvent::ConversationsLoaded(vec![group(&conv)]),
        ClientEvent::List(ListEvent::HiddenSet(vec![conv.clone()])),
        ClientEvent::List(ListEvent::HiddenPin(Some(zalor_model::pin_hash("1234")))),
    ] {
        core.apply(event);
    }
    core.state_mut().open_conversation(&conv);
    assert!(core.state().pin_request().is_some());
    let mut gate = crate::hidden_chats::PinGate::default();
    fits_a_finger("hidden chat PIN", |ui| {
        gate.show(ui.ctx(), &mut core);
    });
}

#[test]
fn the_offer_to_show_chats_anyway_fits_a_finger() {
    let mut state = signed_in_state();
    for event in [
        ClientEvent::List(ListEvent::HiddenPending),
        ClientEvent::ConversationsLoaded(vec![group(&ConvId::new("g"))]),
        ClientEvent::List(ListEvent::HiddenUnavailable),
    ] {
        state.apply(event);
    }
    assert!(state.hidden_check_failed());
    let mut list = crate::chat_list::ChatList::default();
    fits_a_finger("hidden chats unread", |ui| {
        // In a panel, as in the app: the list draws out to the panel's edges.
        egui::CentralPanel::default().show(ui, |ui| list.show(ui, &state));
    });
}

#[test]
fn the_discard_recording_question_fits_a_finger() {
    let capture = zalor_audio::Capture::new(16_000);
    capture.push(&vec![0.2; 32_000], 1);
    let mut voice = crate::voice_rec::VoiceRecorder::default();
    voice.start_with(
        &ConvId::new("g"),
        zalor_audio::Recorder::new(capture, Box::new(())),
    );
    voice.ask_discard();
    fits_a_finger("discard recording", |ui| {
        voice.show(ui);
    });
}

#[test]
fn the_question_before_a_call_fits_a_finger() {
    fits_a_finger("call question", |ui| {
        let name = "A person with a rather long name";
        crate::app::call_question(ui.ctx(), name, true);
    });
}

#[test]
fn the_expired_session_prompt_and_its_question_fit_a_finger() {
    fits_a_finger("expired session", |ui| {
        crate::dialogs::session_expired(ui.ctx(), &zalor_model::State::new());
    });
    let mut several = zalor_model::State::new();
    several.apply(ClientEvent::Accounts(vec![
        zalor_model::RememberedAccount {
            user_id: UserId::new("two"),
            display_name: "A second account with a rather long name".into(),
            avatar_url: None,
        },
    ]));
    fits_a_finger("expired session with other accounts", |ui| {
        crate::dialogs::session_expired(ui.ctx(), &several);
    });
    fits_a_finger("accounts", |ui| {
        crate::switcher::show(ui, &several, crate::switcher::Place::Dialog);
    });
    fits_a_finger("log out question", |ui| {
        crate::app_lock_ui::confirm_logout(ui.ctx(), "test-logout-confirm", 3, &mut false);
    });
}

fn group(conv: &ConvId) -> Conversation {
    Conversation::new(
        conv.clone(),
        ConversationKind::Group { member_count: 3 },
        "A group with a rather long name",
    )
}
