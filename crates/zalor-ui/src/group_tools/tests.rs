//! Forms, intents and headless frames of the tool dialogs and widgets.

use std::sync::mpsc;

use zalor_model::group_tools::{Poll, PollOption, Reminder, Repeat};
use zalor_model::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, ToolCommand, ToolEvent,
    UserId,
};

use super::cards::{PollAction, poll_widget};
use super::*;
use crate::model::{ModelOptions, SharedModel};

fn group() -> ConvId {
    ConvId::new("g:1")
}

fn rig() -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::channel();
    let model = SharedModel::new(Box::new(tx), &ModelOptions::default());
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(group(), ConversationKind::Group { member_count: 3 }, "Nhóm"),
            Conversation::new(
                ConvId::new("u:7"),
                ConversationKind::Direct {
                    peer: UserId::new("7"),
                },
                "Lan",
            ),
        ]));
    }
    rx.try_iter().for_each(drop);
    (model, rx)
}

fn poll() -> Poll {
    Poll {
        id: 5,
        conv: group(),
        creator: UserId::new("me"),
        question: "Ăn gì?".into(),
        options: vec![
            PollOption {
                id: 1,
                content: "Phở".into(),
                votes: 1,
                voted: false,
                voters: vec![UserId::new("7")],
            },
            PollOption {
                id: 2,
                content: "Bún".into(),
                ..PollOption::default()
            },
        ],
        multi: false,
        allow_add: true,
        voter_count: 1,
        ..Poll::default()
    }
}

fn tools(rx: &mpsc::Receiver<Command>) -> Vec<ToolCommand> {
    rx.try_iter()
        .filter_map(|c| match c {
            Command::GroupTools(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// One frame of `f` without a window.
fn frame(ctx: &egui::Context, events: Vec<egui::Event>, f: impl FnMut(&mut egui::Ui)) {
    let mut f = f;
    let input = egui::RawInput {
        events,
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 800.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| f(ui));
    output.textures_delta.clear();
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    ctx
}

#[test]
fn poll_form_builds_the_create_command() {
    let now = time_fmt::now();
    let mut form = PollForm::default();
    form.draft.question = " Đi đâu? ".into();
    form.draft.options = vec!["Biển".into(), " Núi ".into(), String::new()];
    form.draft.anonymous = true;
    assert_eq!(
        form.submit(&group(), now).unwrap(),
        Command::GroupTools(ToolCommand::CreatePoll {
            conv: group(),
            draft: zalor_model::group_tools::PollDraft {
                question: "Đi đâu?".into(),
                options: vec!["Biển".into(), "Núi".into()],
                multi: true,
                allow_add: true,
                hide_results: false,
                anonymous: true,
                deadline: None,
                pin: false,
            }
        })
    );
    form.has_deadline = true;
    form.deadline.quick = Quick::Other;
    form.deadline.date = "nope".into();
    assert!(form.submit(&group(), now).is_err());
    form.deadline.quick = Quick::In15;
    let Ok(Command::GroupTools(ToolCommand::CreatePoll { draft, .. })) = form.submit(&group(), now)
    else {
        panic!("expected a poll");
    };
    assert_eq!(draft.deadline, Some(Timestamp(now.millis() + 900_000)));
    form.draft.options.truncate(1);
    assert!(form.submit(&group(), now).is_err());
}

#[test]
fn reminder_and_note_forms() {
    let now = time_fmt::now();
    let r = Reminder {
        id: "r1".into(),
        conv: group(),
        creator: UserId::new("7"),
        title: "Họp".into(),
        emoji: "📅".into(),
        start: Timestamp(now.millis() + 3_600_000),
        repeat: Repeat::Weekly,
        ..Reminder::default()
    };
    let ToolDialog::Reminder { mut form, .. } = ToolDialog::edit_reminder(&group(), &r) else {
        panic!()
    };
    let Ok(Command::GroupTools(ToolCommand::EditReminder {
        id, creator, draft, ..
    })) = form.submit(&group(), now)
    else {
        panic!("expected an edit");
    };
    assert_eq!((id.as_str(), creator.as_str()), ("r1", "7"));
    assert_eq!(draft.repeat, Repeat::Weekly);
    assert_eq!(draft.emoji, "📅");
    // Minutes only.
    assert!((draft.at.millis() - r.start.millis()).abs() < 60_000);
    form.time = TimeInput::at(Timestamp(now.millis() - 3_600_000), Quick::Other);
    assert!(form.submit(&group(), now).is_err());

    let mut note = NoteForm {
        editing: Some("n1".into()),
        text: " Nội quy ".into(),
        pin: true,
        was_pinned: true,
        error: None,
    };
    assert_eq!(
        note.submit(&group()).unwrap(),
        Command::GroupTools(ToolCommand::EditNote {
            conv: group(),
            id: "n1".into(),
            text: "Nội quy".into(),
            pin: None,
        })
    );
    note.pin = false;
    assert!(matches!(
        note.submit(&group()).unwrap(),
        Command::GroupTools(ToolCommand::EditNote {
            pin: Some(false),
            ..
        })
    ));
    note.text = "  ".into();
    assert!(note.submit(&group()).is_err());
}

#[test]
fn polls_and_notes_only_open_in_groups() {
    let (model, _rx) = rig();
    let mut ui = GroupToolsUi::default();
    let core = model.lock();
    let direct = ConvId::new("u:7");
    assert!(!ui.open(&core, ToolKind::Poll, &direct));
    assert!(!ui.open(&core, ToolKind::Note, &direct));
    assert!(ui.dialog().is_none());
    assert!(ui.open(&core, ToolKind::Reminder, &direct));
    assert!(matches!(ui.dialog(), Some(ToolDialog::Reminder { .. })));
    assert!(ui.open(&core, ToolKind::Poll, &group()));
    assert!(matches!(ui.dialog(), Some(ToolDialog::CreatePoll { .. })));
}

#[test]
fn votes_go_out_optimistically() {
    let (model, rx) = rig();
    let mut ui = GroupToolsUi::default();
    let mut core = model.lock();
    core.apply(ClientEvent::GroupTools(ToolEvent::PollUpdated(poll())));
    ui.handle(
        &mut core,
        Intent::Vote {
            conv: group(),
            poll: 5,
            option: 2,
        },
    );
    assert_eq!(
        tools(&rx),
        [ToolCommand::Vote {
            conv: group(),
            poll: 5,
            options: vec![2],
        }]
    );
    let p = core
        .state()
        .group_tools()
        .board(&group())
        .unwrap()
        .poll(5)
        .unwrap();
    assert!(p.joined && p.options[1].voted);
    ui.handle(
        &mut core,
        Intent::AddOption {
            conv: group(),
            poll: 5,
            text: "Cơm".into(),
        },
    );
    assert_eq!(
        tools(&rx),
        [ToolCommand::AddPollOption {
            conv: group(),
            poll: 5,
            text: "Cơm".into(),
            vote: true,
            keep: vec![],
        }]
    );
    // Opening the details refreshes the poll.
    ui.handle(
        &mut core,
        Intent::Open(ToolDialog::Poll {
            conv: group(),
            poll: 5,
            new_option: String::new(),
        }),
    );
    assert_eq!(
        tools(&rx),
        [ToolCommand::RefreshPoll {
            conv: group(),
            poll: 5
        }]
    );
}

#[test]
fn every_dialog_draws_headless() {
    let (model, rx) = rig();
    let ctx = context();
    let mut ui = GroupToolsUi::default();
    {
        let mut core = model.lock();
        core.apply(ClientEvent::GroupTools(ToolEvent::PollUpdated(poll())));
        let commands = core.state_mut().open_conversation(&group());
        core.dispatch_all(commands);
    }
    let r = Reminder {
        id: "r".into(),
        conv: group(),
        title: "Họp".into(),
        start: Timestamp(time_fmt::now().millis() + 60_000),
        ..Reminder::default()
    };
    let note = zalor_model::group_tools::Note {
        id: "n".into(),
        conv: group(),
        title: "Nội quy".into(),
        ..Default::default()
    };
    let dialogs = [
        ToolDialog::create_poll(&group()),
        ToolDialog::Poll {
            conv: group(),
            poll: 5,
            new_option: String::new(),
        },
        ToolDialog::create_reminder(&group()),
        ToolDialog::edit_reminder(&group(), &r),
        ToolDialog::ReminderInfo {
            conv: group(),
            id: "r".into(),
        },
        ToolDialog::ConfirmDelete {
            conv: group(),
            id: "r".into(),
        },
        ToolDialog::create_note(&group()),
        ToolDialog::edit_note(&group(), &note),
    ];
    for dialog in dialogs {
        ui.dialog = Some(dialog.clone());
        for _ in 0..2 {
            frame(&ctx, Vec::new(), |eui| {
                ui.show(&eui.ctx().clone(), &mut model.lock());
            });
        }
        assert_eq!(ui.dialog.as_ref(), Some(&dialog), "stays open untouched");
    }
    // The open group's board was asked for once.
    assert_eq!(
        tools(&rx)
            .into_iter()
            .filter(|c| matches!(c, ToolCommand::Load { .. }))
            .count(),
        1
    );
    // Escape closes.
    let key = |pressed| egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&ctx, vec![key(true), key(false)], |eui| {
        ui.show(&eui.ctx().clone(), &mut model.lock());
    });
    assert!(ui.dialog.is_none());
}

#[test]
fn due_reminders_show_a_card() {
    let (model, _rx) = rig();
    let ctx = context();
    let mut ui = GroupToolsUi::default();
    model
        .lock()
        .apply(ClientEvent::GroupTools(ToolEvent::ReminderDue {
            conv: group(),
            id: "r".into(),
            title: "Họp".into(),
            emoji: String::new(),
            at: time_fmt::now(),
        }));
    frame(&ctx, Vec::new(), |eui| {
        ui.show(&eui.ctx().clone(), &mut model.lock());
    });
    assert_eq!(model.lock().state().group_tools().due().len(), 1);
    ui.handle(&mut model.lock(), Intent::DismissDue(0));
    assert!(model.lock().state().group_tools().due().is_empty());
}

#[test]
fn clicking_an_option_votes() {
    let ctx = context();
    let p = poll();
    let now = time_fmt::now();
    let mut found = None;
    // Sweep clicks down the widget until one lands on the first option.
    for y in (20..200_u16).step_by(6) {
        let pos = egui::pos2(150.0, f32::from(y));
        let mut action = None;
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        ] {
            frame(&ctx, events, |ui| {
                ui.set_width(300.0);
                if let Some(a) = poll_widget(ui, &p, now) {
                    action = Some(a);
                }
            });
        }
        if let Some(a) = action {
            found = Some(a);
            break;
        }
    }
    assert_eq!(found, Some(PollAction::Vote(1)));
}
