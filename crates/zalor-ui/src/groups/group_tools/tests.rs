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
fn create_poll_needs_a_question_and_two_options() {
    use super::poll_form::ready;
    let mut form = PollForm::default();
    assert!(!ready(&form), "an empty form");
    form.draft.question = "  ".into();
    form.draft.options = vec!["Pho".into(), "Bun".into()];
    assert!(!ready(&form), "a blank question");
    form.draft.question = "Lunch?".into();
    assert!(ready(&form));
    form.draft.options[1] = "   ".into();
    assert!(!ready(&form), "one option is not a poll");
    form.draft.options.push("Com".into());
    assert!(ready(&form), "blank options do not count, three of four do");
}

#[test]
fn the_poll_dialog_is_wider_with_the_settings_open() {
    use super::poll_form::width;
    assert!((width(false) - 482.0).abs() < 0.01);
    assert!((width(true) - 740.0).abs() < 0.01);
}

#[test]
fn the_settings_column_is_kept_for_the_session() {
    let (model, _rx) = rig();
    let ctx = context();
    let mut ui = GroupToolsUi::default();
    assert!(ui.open(&model.lock(), ToolKind::Poll, &group()));
    let Some(ToolDialog::CreatePoll { form, .. }) = &mut ui.dialog else {
        panic!("a poll form");
    };
    assert!(!form.settings_open, "closed at first");
    form.settings_open = true;
    frame(&ctx, Vec::new(), |eui| {
        ui.show(&eui.ctx().clone(), &mut model.lock());
    });
    // Closing and opening again, from the menu or from the info panel, keeps it open.
    ui.dialog = None;
    assert!(ui.open(&model.lock(), ToolKind::Poll, &group()));
    assert!(matches!(
        ui.dialog(),
        Some(ToolDialog::CreatePoll { form, .. }) if form.settings_open
    ));
    ui.dialog = None;
    ui.handle(
        &mut model.lock(),
        Intent::Open(ToolDialog::create_poll(&group())),
    );
    assert!(matches!(
        ui.dialog(),
        Some(ToolDialog::CreatePoll { form, .. }) if form.settings_open
    ));
    // Shut it with the gear's state, and the next one starts narrow again.
    if let Some(ToolDialog::CreatePoll { form, .. }) = &mut ui.dialog {
        form.settings_open = false;
    }
    frame(&ctx, Vec::new(), |eui| {
        ui.show(&eui.ctx().clone(), &mut model.lock());
    });
    ui.dialog = None;
    assert!(ui.open(&model.lock(), ToolKind::Poll, &group()));
    assert!(matches!(
        ui.dialog(),
        Some(ToolDialog::CreatePoll { form, .. }) if !form.settings_open
    ));
}

#[test]
fn the_poll_widget_is_as_tall_as_it_was_measured() {
    let ctx = context();
    let p = poll();
    let now = time_fmt::now();
    for width in [220.0, 349.0] {
        let mut measured = 0.0;
        let mut drawn = 0.0;
        frame(&ctx, Vec::new(), |ui| {
            ui.set_width(width);
            measured = super::cards::poll_widget_height(ui, &p, now, width);
            let top = ui.cursor().min.y;
            poll_widget(ui, &p, now);
            drawn = ui.min_rect().max.y - top;
        });
        assert!(
            (measured - drawn).abs() < 0.5,
            "width {width}: measured {measured}, drawn {drawn}"
        );
    }
}

#[test]
fn the_poll_widget_shows_what_zalo_shows() {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let ctx = context();
    let mut p = poll();
    p.deadline = Some(Timestamp(time_fmt::now().millis() + 3_600_000));
    p.options[0].votes = 14;
    p.options[0].voted = true;
    p.options[0].voters.clear();
    p.voter_count = 15;
    p.joined = true;
    frame(&ctx, Vec::new(), |_| {});
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 800.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        ui.set_width(349.0);
        poll_widget(ui, &p, time_fmt::now());
    });
    output.textures_delta.clear();
    let mut texts = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, &mut texts);
    }
    let has = |s: &str| texts.iter().any(|t| t.contains(s));
    assert!(has("Ăn gì?"), "the question: {texts:?}");
    assert!(has("Finish at"), "the deadline: {texts:?}");
    assert!(has("15 members voted"), "the voters: {texts:?}");
    assert!(has("View votes"), "the button: {texts:?}");
    assert!(has("14"), "the count of the first option: {texts:?}");
}

/// One frame of the tool dialog; returns what it painted.
fn dialog_frame(
    ctx: &egui::Context,
    ui: &mut GroupToolsUi,
    model: &SharedModel,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::ClippedShape> {
    let input = egui::RawInput {
        events,
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 800.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |eui| {
        ui.show(&eui.ctx().clone(), &mut model.lock());
    });
    output.textures_delta.clear();
    output.shapes
}

/// Where the painted text `want` last appears (a modal's button comes after its title).
fn last_text_at(shapes: &[egui::epaint::ClippedShape], want: &str) -> Option<egui::Pos2> {
    fn walk(shape: &egui::Shape, want: &str, found: &mut Option<egui::Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                *found = Some(t.pos + t.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, want, found)),
            _ => {}
        }
    }
    let mut found = None;
    for clipped in shapes {
        walk(&clipped.shape, want, &mut found);
    }
    found
}

/// Clicks the "Create Poll" button of the open dialog.
fn click_create(ctx: &egui::Context, ui: &mut GroupToolsUi, model: &SharedModel) {
    let shapes = dialog_frame(ctx, ui, model, Vec::new());
    let at = last_text_at(&shapes, "Create Poll").expect("the button is painted");
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    dialog_frame(ctx, ui, model, vec![egui::Event::PointerMoved(at)]);
    dialog_frame(ctx, ui, model, vec![button(true)]);
    dialog_frame(ctx, ui, model, vec![button(false)]);
}

/// The Create Poll button does nothing until the question and two options are in, then sends
/// the draft with the toggles as they are.
#[test]
fn the_create_button_sends_the_poll_once_it_is_filled_in() {
    let (model, rx) = rig();
    let ctx = context();
    let mut ui = GroupToolsUi::default();
    assert!(ui.open(&model.lock(), ToolKind::Poll, &group()));
    for _ in 0..3 {
        dialog_frame(&ctx, &mut ui, &model, Vec::new());
    }
    // Empty: nothing is sent and the dialog stays.
    click_create(&ctx, &mut ui, &model);
    assert!(matches!(ui.dialog(), Some(ToolDialog::CreatePoll { .. })));
    assert!(
        tools(&rx)
            .iter()
            .all(|c| !matches!(c, ToolCommand::CreatePoll { .. }))
    );
    // Filled in, with one setting changed: it goes out.
    if let Some(ToolDialog::CreatePoll { form, .. }) = ui.dialog_mut() {
        form.draft.question = "Lunch?".into();
        form.draft.options = vec!["Pho".into(), "Bun".into()];
        form.draft.hide_results = true;
    }
    click_create(&ctx, &mut ui, &model);
    assert!(ui.dialog().is_none(), "the dialog closes");
    let sent: Vec<ToolCommand> = tools(&rx)
        .into_iter()
        .filter(|c| matches!(c, ToolCommand::CreatePoll { .. }))
        .collect();
    let [ToolCommand::CreatePoll { conv, draft }] = sent.as_slice() else {
        panic!("one CreatePoll, got {sent:?}");
    };
    assert_eq!(conv, &group());
    assert_eq!(draft.question, "Lunch?");
    assert_eq!(draft.options, ["Pho", "Bun"]);
    assert!(draft.hide_results && draft.multi && !draft.anonymous);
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

/// The log card's button, as PC picks it: Vote, Change vote, or View votes.
#[test]
fn the_card_button_follows_the_polls_state() {
    use super::cards::card_button;
    let mut p = poll();
    p.joined = false;
    assert_eq!(card_button(&p), "Vote");
    p.joined = true;
    assert_eq!(card_button(&p), "Change vote");
    p.hide_results = true;
    assert_eq!(card_button(&p), "View votes");
    p.hide_results = false;
    p.closed = true;
    assert_eq!(card_button(&p), "View votes");
}

#[test]
fn the_board_draws_each_tab_and_stays_open() {
    use super::board::{BoardTab, BoardView};
    let ctx = context();
    let (model, _rx) = rig();
    let mut core = model.lock();
    core.apply(ClientEvent::GroupTools(ToolEvent::Loaded {
        conv: group(),
        polls: Some(vec![poll()]),
        reminders: Some(vec![Reminder {
            id: "1".into(),
            conv: group(),
            title: "Họp".into(),
            start: time_fmt::now(),
            repeat: Repeat::Daily,
            ..Reminder::default()
        }]),
        notes: Some(Vec::new()),
    }));
    let mut ui = GroupToolsUi::default();
    ui.handle(
        &mut core,
        Intent::Open(ToolDialog::Board {
            conv: group(),
            view: BoardView::default(),
        }),
    );
    for tab in [
        BoardTab::All,
        BoardTab::Pinned,
        BoardTab::Polls,
        BoardTab::Notes,
        BoardTab::Calendar,
    ] {
        if let Some(ToolDialog::Board { view, .. }) = ui.dialog_mut() {
            view.tab = tab;
        }
        for _ in 0..2 {
            frame(&ctx, Vec::new(), |u| ui.show(u.ctx(), &mut core));
        }
        assert!(matches!(ui.dialog(), Some(ToolDialog::Board { .. })));
    }
}

/// Polls and notes are stored unencrypted, and their forms say so in an encrypted chat, and
/// while it is not known which kind the chat is.
#[test]
fn an_encrypted_chat_says_polls_and_notes_are_not_encrypted() {
    for (dialog, key) in [
        (ToolDialog::create_poll(&group()), "e2ee.copy_poll"),
        (ToolDialog::create_note(&group()), "e2ee.copy_note"),
    ] {
        // Known to be plain, known to be encrypted, not known.
        for (listed, encrypted, warns) in [
            (true, false, false),
            (true, true, true),
            (false, false, true),
        ] {
            let (model, _rx) = rig();
            if listed {
                model.lock().apply(ClientEvent::E2eeListed {
                    peers: true,
                    groups: true,
                });
            }
            if encrypted {
                model.lock().apply(ClientEvent::E2eeStatus {
                    conv: group(),
                    status: Some(zalor_model::E2eeStatus::Ready),
                });
            }
            let mut ui = GroupToolsUi {
                dialog: Some(dialog.clone()),
                ..GroupToolsUi::default()
            };
            let ctx = context();
            let mut shapes = Vec::new();
            for _ in 0..4 {
                shapes = dialog_frame(&ctx, &mut ui, &model, Vec::new());
            }
            let said = last_text_at(&shapes, crate::i18n::t(key)).is_some();
            assert_eq!(said, warns, "{key}");
        }
    }
}

#[test]
fn every_dialog_fits_a_finger() {
    let (model, _rx) = rig();
    let mut core = model.lock();
    core.apply(ClientEvent::GroupTools(ToolEvent::PollUpdated(poll())));
    let id = || "r".to_owned();
    for (what, dialog) in [
        (
            "zalor-board",
            ToolDialog::Board {
                conv: group(),
                view: board::BoardView::default(),
            },
        ),
        ("zalor-create-poll", ToolDialog::create_poll(&group())),
        (
            "zalor-poll",
            ToolDialog::Poll {
                conv: group(),
                poll: 5,
                new_option: String::new(),
            },
        ),
        ("zalor-reminder", ToolDialog::create_reminder(&group())),
        (
            "zalor-reminder-info",
            ToolDialog::ReminderInfo {
                conv: group(),
                id: id(),
            },
        ),
        (
            "zalor-reminder-delete",
            ToolDialog::ConfirmDelete {
                conv: group(),
                id: id(),
            },
        ),
        ("zalor-note", ToolDialog::create_note(&group())),
    ] {
        let mut tools = GroupToolsUi {
            dialog: Some(dialog),
            ..GroupToolsUi::default()
        };
        crate::responsive_tests::fits_a_finger(what, |ui| tools.show(ui.ctx(), &mut core));
    }
}
