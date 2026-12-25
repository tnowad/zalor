use zalor_model::{Account, ClientEvent, Conversation, ListEvent, Profile, Timestamp};

use super::*;
use crate::i18n::{Lang, with_lang};

fn state() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    state.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    let group = |id: &str, name: &str, at: i64| {
        let mut c = Conversation::new(
            ConvId::new(id),
            ConversationKind::Group { member_count: 3 },
            name,
        );
        c.last_activity = Timestamp(at);
        c
    };
    state.apply(ClientEvent::ConversationsLoaded(vec![
        group("g:1", "Gia đình Đặng", 1),
        group("g:2", "Gia đình Nguyễn", 2),
        group("g:3", "Bí mật", 3),
    ]));
    state.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("u9"),
        display_name: "Đỗ Thị Hường".into(),
        avatar_url: None,
    }]));
    state.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
        "g:3",
    )])));
    state
}

/// A context that has drawn a frame: the keys' names are looked up in the fonts.
fn drawn(os: egui::os::OperatingSystem) -> Context {
    let ctx = Context::default();
    ctx.set_os(os);
    crate::fonts::install(&ctx);
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .textures_delta
        .clear();
    ctx
}

/// The titles, the same with both desktops' keys beside them.
fn titles(state: &State, query: &str, recent: &[Pick]) -> Vec<String> {
    let [nix, mac] = [
        egui::os::OperatingSystem::Nix,
        egui::os::OperatingSystem::Mac,
    ]
    .map(|os| titles_on(os, state, query, recent));
    assert_eq!(nix, mac);
    nix
}

fn titles_on(
    os: egui::os::OperatingSystem,
    state: &State,
    query: &str,
    recent: &[Pick],
) -> Vec<String> {
    rows(state, query, recent, &drawn(os))
        .into_iter()
        .map(|i| i.title)
        .collect()
}

#[test]
fn accents_are_optional_and_the_newest_or_last_used_comes_first() {
    let state = state();
    assert_eq!(
        titles(&state, "gia dinh", &[]),
        ["Gia đình Nguyễn", "Gia đình Đặng"]
    );
    let used = [Pick::Chat(ConvId::new("g:1"))];
    assert_eq!(
        titles(&state, "gia dinh", &used),
        ["Gia đình Đặng", "Gia đình Nguyễn"]
    );
    assert_eq!(titles(&state, "", &used)[0], "Gia đình Đặng");
    assert_eq!(titles(&state, "do thi huong", &[]), ["Đỗ Thị Hường"]);
    assert_eq!(titles(&state, "gdn", &[]), ["Gia đình Nguyễn"]);
}

#[test]
fn settings_and_actions_are_listed() {
    let state = state();
    with_lang(Lang::Vi, || {
        assert!(titles(&state, "tao nhom", &[]).contains(&"Tạo nhóm".to_owned()));
    });
    with_lang(Lang::En, || {
        let ctx = drawn(egui::os::OperatingSystem::Mac);
        let found = rows(&state, "privacy", &[], &ctx);
        assert!(
            found
                .iter()
                .any(|i| i.pick == Pick::Settings(Page::Privacy))
        );
    });
}

#[test]
fn a_hidden_chat_never_appears_even_as_a_recent_one() {
    let state = state();
    let used = [Pick::Chat(ConvId::new("g:3"))];
    assert!(!titles(&state, "", &used).contains(&"Bí mật".to_owned()));
    assert!(titles(&state, "bi mat", &used).is_empty());
}

/// Telex, VNI and the other input methods: while a syllable is being composed, Enter ends it
/// and picks nothing.
#[test]
fn enter_does_not_pick_while_an_input_method_composes() {
    let state = state();
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut palette = Palette::default();
    palette.toggle();
    let mut frame = |events: Vec<egui::Event>| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut picked = None;
        ctx.run_ui(input, |ui| picked = palette.show(ui.ctx(), &state))
            .textures_delta
            .clear();
        picked.is_some()
    };
    let enter = || egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(Vec::new());
    frame(Vec::new());
    frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "gia".into(),
        active_range_chars: None,
    })]);
    assert!(!frame(vec![enter()]));
}
