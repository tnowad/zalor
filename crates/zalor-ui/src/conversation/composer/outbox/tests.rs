mod layout;

use super::*;
use zalor_model::outbox::OutboxRow;
use zalor_model::{
    Account, ClientEvent, Conversation, ConversationKind, MessageBody, RichText, Timestamp, UserId,
};

fn conv() -> ConvId {
    ConvId::new("u:1")
}

fn entry(id: u64, state: OutboxState) -> OutboxEntry {
    OutboxEntry {
        conv: conv(),
        queued_at: Timestamp(1),
        state,
        rows: vec![OutboxRow {
            local_id: LocalId(id),
            body: MessageBody::Text("x".into()),
        }],
        editable: Some(Box::new((RichText::plain("x"), None))),
    }
}

fn state(connection: ConnectionState, entries: Vec<OutboxEntry>) -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv(),
        ConversationKind::Direct {
            peer: UserId::new("1"),
        },
        "A",
    )]));
    s.apply(ClientEvent::Connection(connection));
    s.apply(ClientEvent::Outbox(entries));
    s
}

#[test]
fn the_line_is_silent_when_all_is_well_and_patient_with_a_blip() {
    let online = state(ConnectionState::Online, Vec::new());
    assert_eq!(line(&online, &conv(), false, false), None);
    let one = state(
        ConnectionState::Online,
        vec![entry(1, OutboxState::Sending)],
    );
    assert_eq!(line(&one, &conv(), false, false), None, "one on its way");
    let off = state(ConnectionState::Offline, Vec::new());
    assert_eq!(line(&off, &conv(), true, false), None);
    assert_eq!(
        line(&off, &conv(), false, false).as_deref(),
        Some("Offline")
    );
}

#[test]
fn it_says_what_waits_how_far_it_got_and_what_needs_the_user() {
    use OutboxState::{Sending, Waiting};
    let off = state(
        ConnectionState::Offline,
        vec![entry(1, Waiting), entry(2, Waiting)],
    );
    assert_eq!(
        line(&off, &conv(), true, false).as_deref(),
        Some("Offline · 2 waiting to be sent")
    );
    let going = state(
        ConnectionState::Online,
        vec![entry(1, Sending), entry(2, Waiting), entry(3, Waiting)],
    );
    assert_eq!(
        line(&going, &conv(), false, false).as_deref(),
        Some("Sending 1 of 3")
    );
    let stuck = state(
        ConnectionState::Online,
        vec![entry(1, OutboxState::Failed(WAITING_FOR_PHONE.into()))],
    );
    assert_eq!(
        line(&stuck, &conv(), false, false).as_deref(),
        Some("Waiting for your phone · 1 not sent")
    );
}

#[test]
fn where_the_window_says_the_connection_the_line_keeps_to_the_queue() {
    use OutboxState::Waiting;
    let off = state(ConnectionState::Offline, vec![entry(1, Waiting)]);
    assert_eq!(
        line(&off, &conv(), false, true).as_deref(),
        Some("1 waiting to be sent")
    );
    let quiet = state(ConnectionState::Offline, Vec::new());
    assert_eq!(line(&quiet, &conv(), false, true), None);
}

#[test]
fn without_an_open_chat_only_what_needs_saying_is_said() {
    let online = state(
        ConnectionState::Online,
        vec![entry(1, OutboxState::Sending)],
    );
    assert_eq!(waiting_words(&online), None);
    let failed = OutboxState::Failed("outbox.reason_left".into());
    let gone = state(ConnectionState::Online, vec![entry(1, failed)]);
    assert_eq!(waiting_words(&gone).as_deref(), Some("1 not sent"));
}

#[test]
fn pause_sending_is_asked_for_by_its_button() {
    let state = state(
        ConnectionState::Online,
        vec![entry(1, OutboxState::Waiting)],
    );
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    ctx.enable_accesskit();
    let mut panel = Panel {
        open: true,
        offline_since: None,
    };
    let mut frame = |events: Vec<egui::Event>| {
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            panel.show(ui, &state, &conv(), true, &mut actions);
        });
        out.textures_delta.clear();
        (actions, out.platform_output.accesskit_update)
    };
    frame(Vec::new());
    let (_, update) = frame(Vec::new());
    let name = crate::i18n::t("outbox.pause");
    let at = update
        .expect("a tree")
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(name))
        .and_then(|(_, n)| n.bounds())
        .expect("the button");
    #[allow(clippy::cast_possible_truncation)]
    let pos = egui::pos2(
        f64::midpoint(at.x0, at.x1) as f32,
        f64::midpoint(at.y0, at.y1) as f32,
    );
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![egui::Event::PointerMoved(pos)]);
    frame(vec![press(true)]);
    let (actions, _) = frame(vec![press(false)]);
    assert_eq!(actions, [OutboxAction::Hold]);
}
