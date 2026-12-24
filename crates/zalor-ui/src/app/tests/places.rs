//! A place asked for from the details page, in the whole app.

use zalor_model::{ClientEvent, MessageBody, MsgId, Timestamp, UserId};

use crate::ui_tests::perf_tests::{Bench, big_conv, model_with};

/// A message with a place in `big_conv`, and its row.
fn with_a_place(bench: &Bench) -> u64 {
    let model = bench.app.model().clone();
    let mut core = model.lock();
    core.apply(ClientEvent::MessageReceived {
        conv: big_conv(),
        message: zalor_model::IncomingMessage {
            server_id: MsgId::new("place"),
            local_id: None,
            sender: UserId::new("u1"),
            ts: Timestamp(1_800_000_000_000),
            body: MessageBody::Location(zalor_model::Location {
                lat: "21".into(),
                lng: "105".into(),
                ..zalor_model::Location::default()
            }),
            reactions: zalor_model::Reactions::default(),
        },
    });
    let messages = core.state().messages(&big_conv()).unwrap();
    messages.by_server_id(&MsgId::new("place")).unwrap().uid
}

/// Presses the painted button `label`; whether that copied the coordinates.
fn press_copies(bench: &mut Bench, label: &str) -> bool {
    fn find(shape: &egui::Shape, want: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, want)),
            _ => None,
        }
    }
    let (output, _) = bench.run(Vec::new());
    let pos = output
        .shapes
        .iter()
        .find_map(|s| find(&s.shape, label))
        .unwrap_or_else(|| panic!("{label} is not painted"));
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
    let (output, _) = bench.run(vec![button(false)]);
    output
        .platform_output
        .commands
        .iter()
        .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "21, 105"))
}

#[test]
fn a_place_from_the_details_page_opens_above_it() {
    for size in [egui::vec2(360.0, 800.0), egui::vec2(800.0, 360.0)] {
        let (model, _commands) = model_with(20);
        model
            .lock()
            .apply(ClientEvent::List(zalor_model::ListEvent::HiddenSet(
                Vec::new(),
            )));
        let mut bench = Bench::new(model, size);
        let model = bench.app.model().clone();
        let commands = model.lock().state_mut().open_conversation(&big_conv());
        model.lock().dispatch_all(commands);
        bench.frame(Vec::new());
        let uid = with_a_place(&bench);
        bench.app.info_drawer = true;
        bench.settle(10);
        // What a row of "Places" does.
        crate::place_ui::request(&bench.ctx, uid);
        bench.settle(10);
        assert!(
            press_copies(&mut bench, crate::i18n::t("place.copy")),
            "{size}"
        );
    }
}
