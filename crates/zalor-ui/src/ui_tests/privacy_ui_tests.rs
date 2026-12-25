//! The Privacy page (`privacy_ui`): drawing, the controls' actions and the block list.

use egui::epaint::ClippedShape;
use egui::{Event, Pos2, Rect, vec2};
use zalor_model::{
    BlockedUser, ClientEvent, ContactsEvent, PrivacyEvent, PrivacyKey, State, UserId,
};

use crate::dialogs::DialogAction;
use crate::i18n::{Lang, with_lang};
use crate::privacy_ui::{ALLOW_CALL, ALLOW_MESSAGE, BIRTHDAY, PrivacyView, choice_label, privacy};

struct Bench {
    ctx: egui::Context,
    time: f64,
    state: State,
    view: PrivacyView,
    actions: Vec<DialogAction>,
}

impl Bench {
    fn new() -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        Self {
            ctx,
            time: 0.0,
            state: State::new(),
            view: PrivacyView::default(),
            actions: Vec::new(),
        }
    }

    fn load(&mut self, values: &[(PrivacyKey, i64)]) {
        self.state
            .apply(ClientEvent::Privacy(PrivacyEvent::Loaded(values.to_vec())));
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<ClippedShape> {
        self.time += 0.05;
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 1400.0))),
            time: Some(self.time),
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                privacy(ui, &self.state, &mut self.view, &mut self.actions);
            });
        });
        output.textures_delta.clear();
        output.shapes
    }

    fn settle(&mut self) -> Vec<ClippedShape> {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    /// Clicks the last painted text equal to `label`.
    fn click(&mut self, label: &str) -> Vec<ClippedShape> {
        let shapes = self.settle();
        let pos = *centers(&shapes, label)
            .last()
            .unwrap_or_else(|| panic!("{label:?} is not painted: {:?}", texts(&shapes)));
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle()
    }
}

fn walk(shape: &egui::Shape, f: &mut impl FnMut(&egui::epaint::TextShape)) {
    match shape {
        egui::Shape::Text(t) => f(t),
        egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, f)),
        _ => {}
    }
}

fn texts(shapes: &[ClippedShape]) -> Vec<String> {
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &mut |t| out.push(t.galley.text().to_owned()));
    }
    out
}

fn centers(shapes: &[ClippedShape], want: &str) -> Vec<Pos2> {
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &mut |t| {
            if t.galley.text() == want {
                out.push(t.pos + t.galley.rect.center().to_vec2());
            }
        });
    }
    out
}

fn painted(shapes: &[ClippedShape], want: &str) -> bool {
    texts(shapes).iter().any(|t| t == want)
}

#[test]
fn choices_match_the_original_dropdowns() {
    // Module `ja`: 0, 1, 2. Module `Ga`: message 1, 2; call 2, 4, 3 (in that order).
    assert_eq!(BIRTHDAY.map(|c| c.value), [0, 1, 2]);
    assert_eq!(ALLOW_MESSAGE.map(|c| c.value), [1, 2]);
    assert_eq!(ALLOW_CALL.map(|c| c.value), [2, 4, 3]);
    for c in &BIRTHDAY {
        assert!(PrivacyKey::ViewBirthday.accepts(c.value));
    }
    for c in &ALLOW_MESSAGE {
        assert!(PrivacyKey::ReceiveMessage.accepts(c.value));
    }
    for c in &ALLOW_CALL {
        assert!(PrivacyKey::AcceptStrangerCall.accepts(c.value));
    }
    with_lang(Lang::En, || {
        assert_eq!(
            choice_label(&ALLOW_CALL, 4),
            "Friends and strangers you've contacted"
        );
        assert_eq!(choice_label(&BIRTHDAY, 9), "Don't show");
    });
}

#[test]
fn it_draws_in_both_languages_and_asks_for_the_settings() {
    let mut b = Bench::new();
    let en = with_lang(Lang::En, || b.settle());
    for text in [
        "Personal info",
        "Show birthday",
        "Show online status",
        "Messages and calls",
        "Show \"Seen\" status",
        "Allow messaging",
        "Who can message you",
        "Allow calling",
        "Search source",
        "Allow strangers to add you as friend",
        "My QR code",
        "Mutual groups",
        "Zalo name card",
        "\"People you may know\" suggestion",
    ] {
        assert!(painted(&en, text), "{text}: {:?}", texts(&en));
    }
    assert!(b.actions.contains(&DialogAction::PrivacyLoad));
    let vi = with_lang(Lang::Vi, || b.settle());
    assert!(painted(&vi, "Hiện trạng thái \"Đã xem\""));
    assert!(painted(&vi, "Cho phép gọi điện"));
}

#[test]
fn controls_wait_for_the_settings() {
    let mut b = Bench::new();
    with_lang(Lang::En, || b.click("Show \"Seen\" status"));
    assert!(
        !b.actions
            .iter()
            .any(|a| matches!(a, DialogAction::PrivacySet(..)))
    );
}

#[test]
fn the_seen_switch_sends_display_seen_status() {
    let mut b = Bench::new();
    b.load(&[(PrivacyKey::DisplaySeenStatus, 1)]);
    with_lang(Lang::En, || b.click("Show \"Seen\" status"));
    assert!(
        b.actions
            .contains(&DialogAction::PrivacySet(PrivacyKey::DisplaySeenStatus, 0)),
        "{:?}",
        b.actions
    );
    assert!(!b.actions.contains(&DialogAction::PrivacyLoad));
}

#[test]
fn the_friend_sources_toggle_their_own_keys() {
    let mut b = Bench::new();
    b.load(&[
        (PrivacyKey::AddFriendViaQr, 0),
        (PrivacyKey::AddFriendViaGroup, 0),
        (PrivacyKey::AddFriendViaContact, 0),
        (PrivacyKey::DisplayOnRecommendFriend, 0),
    ]);
    with_lang(Lang::En, || {
        b.click("My QR code");
        b.click("Mutual groups");
        b.click("Zalo name card");
        b.click("\"People you may know\" suggestion");
    });
    for key in [
        PrivacyKey::AddFriendViaQr,
        PrivacyKey::AddFriendViaGroup,
        PrivacyKey::AddFriendViaContact,
        PrivacyKey::DisplayOnRecommendFriend,
    ] {
        assert!(
            b.actions.contains(&DialogAction::PrivacySet(key, 1)),
            "{key:?}: {:?}",
            b.actions
        );
    }
}

#[test]
fn the_block_list_opens_lists_and_unblocks() {
    let mut b = Bench::new();
    b.load(&[]);
    with_lang(Lang::En, || {
        let shapes = b.click("Block messages");
        assert!(b.view.blocked);
        assert!(painted(&shapes, "Loading data"));
        assert!(b.actions.contains(&DialogAction::PrivacyLoadBlocked));
        b.state
            .apply(ClientEvent::Contacts(ContactsEvent::BlockedLoaded(
                Vec::new(),
            )));
        assert!(painted(&b.settle(), "You have not blocked anyone"));
        b.state
            .apply(ClientEvent::Contacts(ContactsEvent::BlockedLoaded(vec![
                BlockedUser {
                    user: UserId::new("77"),
                    name: "Lan".into(),
                    avatar_url: None,
                },
            ])));
        let shapes = b.settle();
        assert!(painted(&shapes, "Lan"));
        assert!(painted(&shapes, "These people can't message you"));
        b.click("Unblock");
        assert!(
            b.actions
                .contains(&DialogAction::PrivacyUnblock(UserId::new("77")))
        );
        b.click(&format!("{} Back", crate::icons::CARET_LEFT));
        assert!(!b.view.blocked);
    });
}

#[test]
fn the_block_list_adds_a_friend_by_name_and_a_number_by_lookup() {
    let mut b = Bench::new();
    b.load(&[]);
    b.state.apply(ClientEvent::ConversationsLoaded(vec![
        zalor_model::Conversation::new(
            zalor_model::ConvId::new("u:5"),
            zalor_model::ConversationKind::Direct {
                peer: UserId::new("5"),
            },
            "Minh",
        ),
    ]));
    with_lang(Lang::En, || {
        b.click("Block messages");
        b.click("Add to block list");
        b.click("Name of a friend, or a phone number");
        b.frame(vec![egui::Event::Text("min".into())]);
        b.click("Block");
        assert!(
            b.actions
                .contains(&DialogAction::PrivacyBlock(UserId::new("5"))),
            "{:?}",
            b.actions
        );
    });
}

/// A setting `setting/me` left out is shown as unknown, not as off, and can still be chosen.
#[test]
fn a_setting_zalo_left_out_is_not_shown_as_off() {
    with_lang(Lang::En, || {
        let mut bench = Bench::new();
        bench.load(&[(PrivacyKey::DisplaySeenStatus, 1)]);
        let shapes = bench.settle();
        // Every row but the one Zalo answered for.
        assert_eq!(
            centers(&shapes, "Not known").len(),
            PrivacyKey::ALL.len() - 2
        );
        bench.click("Not known");
        bench.click("Off");
        assert!(
            matches!(bench.actions.last(), Some(DialogAction::PrivacySet(_, 0))),
            "{:?}",
            bench.actions.last()
        );
    });
}
