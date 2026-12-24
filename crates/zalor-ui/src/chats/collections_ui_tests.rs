//! The collections dialog, drawn without a window at phone and desktop sizes.

use zalor_model::{Account, ClientEvent, MessageBody, State, Timestamp, UserId};

use super::*;

fn item(server: &str, text: &str) -> StarredMessage {
    StarredMessage {
        encrypted: false,
        conv: ConvId::new("a"),
        server_id: MsgId::new(server),
        sender: UserId::new("bob"),
        outgoing: false,
        ts: Timestamp(1),
        body: MessageBody::Text(text.into()),
        starred_at: Timestamp(2),
    }
}

#[test]
fn search_finds_by_text_and_every_view_draws() {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let mut id = 0;
    state.organize(|o| {
        id = o.collections.create("Trip").unwrap();
        o.collections.add(id, item("1", "Đà Lạt tickets"));
        o.collections.add(id, item("2", "hotel"))
    });
    let c = state.organizer().collections.get(id).unwrap();
    assert_eq!(matching(&state, c, "").count(), 2);
    assert_eq!(matching(&state, c, "da lat").count(), 1);
    assert_eq!(matching(&state, c, "nothing").count(), 0);

    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    for size in [egui::vec2(320.0, 568.0), egui::vec2(1280.0, 800.0)] {
        let mut ui_state = CollectionsUi::default();
        for view in [
            View::List,
            View::One(id),
            View::Add(Box::new(item("3", "x"))),
        ] {
            ui_state.view = Some(view);
            ui_state.renaming = true;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui_state.body(ui, &state);
            });
            out.textures_delta.clear();
        }
    }
}

#[test]
fn the_dialog_keeps_its_text_off_the_edges() {
    let (model, _commands) = crate::responsive_tests::signed_in_model();
    let mut core = model.lock();
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut dialog = CollectionsUi::default();
    dialog.open();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 568.0));
    let mut left = None;
    for frame in 0..6 {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(f64::from(frame)),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            dialog.show(ui.ctx(), &mut core);
        });
        out.textures_delta.clear();
        left = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(text) if text.galley.text() == t("collections.local") => {
                Some(text.pos.x + text.galley.rect.left())
            }
            _ => None,
        });
    }
    let left = left.expect("the note is drawn");
    assert!(left >= crate::tokens::space::M, "text starts at {left}");
}

#[test]
fn a_message_recalled_while_the_dialog_is_open_is_not_added() {
    let (model, _commands) = crate::responsive_tests::signed_in_model();
    let mut core = model.lock();
    let conv = ConvId::new("a");
    core.state_mut().apply(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: zalor_model::IncomingMessage {
            server_id: MsgId::new("77"),
            local_id: None,
            sender: UserId::new("bob"),
            ts: Timestamp(1_700_000_000_000),
            body: MessageBody::Text("kept?".into()),
            reactions: zalor_model::Reactions::default(),
        },
    });
    let mut id = 0;
    core.state_mut().organize(|o| {
        id = o.collections.create("Trip").unwrap();
        true
    });
    let mut picked = item("77", "kept?");
    picked.conv = conv.clone();
    let held = |core: &ModelCore| {
        core.state()
            .organizer()
            .collections
            .get(id)
            .unwrap()
            .items
            .len()
    };
    let mut dialog = CollectionsUi::default();
    dialog.add(picked.clone());
    dialog.act(&mut core, Act::AddTo(id));
    assert_eq!(held(&core), 1, "while it is there it is added");
    core.state_mut()
        .organize(|o| o.collections.remove(id, &conv, &MsgId::new("77")));

    dialog.add(picked);
    core.state_mut().apply(ClientEvent::MessageRecalled {
        conv,
        msg: MsgId::new("77"),
    });
    dialog.act(&mut core, Act::AddTo(id));
    assert_eq!(held(&core), 0);
    assert!(dialog.view.is_none(), "the dialog closes");
}

#[test]
fn deleting_a_collection_is_confirmed_as_delete() {
    let (model, _commands) = crate::responsive_tests::signed_in_model();
    let mut core = model.lock();
    let mut id = 0;
    core.state_mut().organize(|o| {
        id = o.collections.create("Trip").unwrap();
        true
    });
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut dialog = CollectionsUi::default();
    dialog.open();
    dialog.deleting = Some(id);
    let mut texts = Vec::new();
    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            dialog.show(ui.ctx(), &mut core);
        });
        out.textures_delta.clear();
        texts = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect();
    }
    assert!(texts.iter().any(|s| s == t("common.delete")), "{texts:?}");
    assert!(!texts.iter().any(|s| s == t("list.delete")), "{texts:?}");
}
