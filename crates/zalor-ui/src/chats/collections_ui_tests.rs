//! The collections dialog, drawn without a window at phone and desktop sizes.

use zalor_model::{Account, ClientEvent, MessageBody, State, Timestamp, UserId};

use super::*;

fn item(server: &str, text: &str) -> StarredMessage {
    StarredMessage {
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
