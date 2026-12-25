//! Headless tests of the responsive layout (docs: [`crate::layout`]) and of the message log's
//! scrolling: which panes show at a width, the single-pane navigation, the info drawer, modals
//! in small windows, the remembered list width and zoom, and the scroll position when history
//! is prepended or new messages arrive.

use crate::test_support::{click, click_at, frames, text_at, texts};
use std::sync::mpsc;

use egui::{Event, Pos2, vec2};
use zalor_model::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, IncomingMessage,
    MessageBody, MsgId, Profile, Timestamp, UserId,
};

use crate::dialogs::{Dialog, Page};
use crate::layout::{LayoutMode, UiPrefs};
use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::rail::Section;
use crate::{icons, layout};

/// Both desktops' keys, so that a Mac's are tried without a Mac: a test of keys runs for each,
/// on a context set to it.
pub(crate) const SYSTEMS: [egui::os::OperatingSystem; 2] = [
    egui::os::OperatingSystem::Nix,
    egui::os::OperatingSystem::Mac,
];

/// What the window system reports with the command key held: Control, or Command.
pub(crate) fn command(os: egui::os::OperatingSystem) -> egui::Modifiers {
    egui::Modifiers {
        ctrl: !os.is_mac(),
        mac_cmd: os.is_mac(),
        command: true,
        ..egui::Modifiers::NONE
    }
}

/// The centre of the last painted text equal to `want` (the header's sidebar icon is painted
/// after the rail's identical one).
fn last_text_at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    fn walk(shape: &egui::Shape, want: &str, out: &mut Option<Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                *out = Some(t.pos + t.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, want, out)),
            _ => {}
        }
    }
    let mut out = None;
    for s in &output.shapes {
        walk(&s.shape, want, &mut out);
    }
    out
}

fn painted(output: &egui::FullOutput, want: &str) -> bool {
    texts(output).iter().any(|t| t == want)
}

fn message(i: i64, sender: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("m{i}")),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(1_700_000_000_000 + i * 60_000),
        body: MessageBody::Text(format!("tin nhắn số {i}")),
        reactions: zalor_model::Reactions::default(),
    }
}

/// Signed in with a group "Nhóm" (`g:1`) of `history` messages (ids `first..first+history`)
/// and a 1-1 chat with Lan; nothing open.
fn model(first: i64, history: i64) -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("lan"),
            display_name: "Nguyễn Lan".into(),
            avatar_url: None,
        }]));
        core.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("g:1"),
                ConversationKind::Group { member_count: 7 },
                "Nhóm",
            ),
            Conversation::new(
                ConvId::new("u:lan"),
                ConversationKind::Direct {
                    peer: UserId::new("lan"),
                },
                "Lan",
            ),
        ]));
        if history > 0 {
            core.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new("g:1"),
                messages: (first..first + history)
                    .map(|i| message(i, if i % 2 == 0 { "me" } else { "lan" }))
                    .collect(),
                has_older: true,
            });
        }
    }
    (model, commands)
}

/// The group's chat-list row text: a group without its own picture shows the avatar cluster
/// instead of the people glyph, so the name stands alone.
fn group_row() -> String {
    "Nhóm".to_owned()
}

fn open(bench: &Bench, conv: &str) {
    let mut core = bench.app.model().lock();
    let commands = core.state_mut().open_conversation(&ConvId::new(conv));
    core.dispatch_all(commands);
}

fn active(bench: &Bench) -> Option<ConvId> {
    bench.app.model().lock().state().active().cloned()
}

#[test]
fn layout_mode_follows_the_window_width() {
    for (width, mode) in [
        (480.0, LayoutMode::Narrow),
        (1000.0, LayoutMode::Medium),
        (1920.0, LayoutMode::Wide),
    ] {
        let (model, _commands) = model(0, 0);
        let mut bench = Bench::new(model, vec2(width, 800.0));
        open(&bench, "g:1");
        let output = frames(&mut bench, 3);
        assert_eq!(bench.app.mode(), mode, "at {width}");
        // The docked info panel shows only when wide; narrow has a back button instead of the
        // rail; the others have the rail and the chat list beside the conversation.
        assert_eq!(painted(&output, "Group Info"), mode == LayoutMode::Wide);
        assert_eq!(
            painted(&output, icons::CARET_LEFT),
            mode == LayoutMode::Narrow
        );
        assert_eq!(
            painted(&output, icons::CHAT_CIRCLE_DOTS),
            mode != LayoutMode::Narrow
        );
        assert_eq!(
            painted(&output, "Lan"),
            mode != LayoutMode::Narrow,
            "chat list"
        );
    }
}

/// Narrow: the list fills the window with a bottom nav bar; opening a chat replaces it with
/// the conversation and a back button; back returns to the list. Contacts skip the nav column.
#[test]
fn narrow_single_pane_navigation() {
    let (model, _commands) = model(0, 3);
    let mut bench = Bench::new(model, vec2(480.0, 800.0));
    let output = frames(&mut bench, 2);
    assert!(painted(&output, &group_row()) && painted(&output, "Lan"));
    let bar = text_at(&output, icons::CHAT_CIRCLE_DOTS).expect("bottom bar");
    assert!(
        bar.y > 800.0 - layout::NAV_BAR_HEIGHT,
        "the bar is at the bottom: {bar:?}"
    );
    assert!(!painted(&output, "Welcome to zalor"));

    let output = click(&mut bench, &group_row());
    assert_eq!(active(&bench), Some(ConvId::new("g:1")));
    assert!(painted(&output, icons::CARET_LEFT), "back button");
    assert!(painted(&output, "tin nhắn số 2"));
    assert!(!painted(&output, "Lan"), "the list is gone");
    assert!(
        !painted(&output, icons::CHAT_CIRCLE_DOTS),
        "no nav bar in a chat"
    );

    let output = click(&mut bench, icons::CARET_LEFT);
    assert_eq!(active(&bench), None);
    assert!(painted(&output, &group_row()) && painted(&output, "Lan"));

    // Contacts from the bar: the friends list, without the nav column.
    let output = click(&mut bench, icons::ADDRESS_BOOK);
    assert_eq!(bench.app.section(), Section::Contacts);
    assert!(painted(&output, "Nguyễn Lan"));
    // The switcher: each name under its icon, not beside it as in the column.
    let name = text_at(&output, "Groups and communities").expect("the switcher's label");
    let icon = text_at(&output, icons::USERS_THREE).expect("the switcher's icon");
    assert!(name.y > icon.y + 8.0, "{name:?} {icon:?}");
    // The bar's settings tile opens the settings modal, which fits the window.
    let output = click(&mut bench, icons::GEAR_SIX);
    assert_eq!(bench.app.dialog(), Some(Dialog::Settings(Page::General)));
    for tab in ["General", "Zoom"] {
        let at = text_at(&output, tab).unwrap_or_else(|| panic!("{tab:?}: {:?}", texts(&output)));
        assert!(
            at.x > 0.0 && at.x < 480.0,
            "{tab:?} at {at:?} is off screen"
        );
    }
    // The other pages are in the dropdown under the title.
    let output = click(&mut bench, "General");
    for tab in ["Notifications", "Shortcuts", "Sync & backup", "About"] {
        assert!(painted(&output, tab), "{tab:?}: {:?}", texts(&output));
    }
}

/// Medium: the info panel is a drawer the header opens and Escape closes.
#[test]
fn info_drawer_in_medium_layout() {
    let (model, _commands) = model(0, 3);
    let mut bench = Bench::new(model, vec2(1000.0, 700.0));
    open(&bench, "g:1");
    let output = frames(&mut bench, 2);
    assert!(!painted(&output, "Group Info"));
    let pos = last_text_at(&frames(&mut bench, 1), icons::SIDEBAR_SIMPLE).expect("header toggle");
    let output = click_at(&mut bench, pos);
    assert!(painted(&output, "Group Info"), "{:?}", texts(&output));
    let title = text_at(&output, "Group Info").unwrap();
    assert!(
        title.x > 1000.0 - crate::info_panel::WIDTH,
        "on the right: {title:?}"
    );
    let escape = Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![escape]);
    let output = frames(&mut bench, 2);
    assert!(!painted(&output, "Group Info"));
    // Going wide docks it (open by default there).
    bench.size = vec2(1600.0, 900.0);
    let output = frames(&mut bench, 2);
    assert!(painted(&output, "Group Info"));
}

/// The list's width and the zoom reach the desktop hooks as preferences; saved ones apply.
#[test]
fn prefs_are_applied_and_reported() {
    for os in SYSTEMS {
        let (model, _commands) = model(0, 0);
        let mut bench = Bench::new(model, vec2(1200.0, 800.0));
        bench.ctx.set_os(os);
        let saved = UiPrefs {
            zoom: 1.0,
            chat_list_width: 400.0,
            sidebar_collapsed: true,
            info_open: false,
        };
        bench.app = crate::UiApp::new(bench.app.model().clone()).with_prefs(saved);
        frames(&mut bench, 2);
        assert_eq!(bench.app.prefs(), saved);
        let ctrl_plus = Event::Key {
            key: egui::Key::Plus,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: command(os),
        };
        bench.run(vec![ctrl_plus]);
        frames(&mut bench, 1);
        assert!((bench.app.prefs().zoom - 1.1).abs() < 1e-4);
        assert!((bench.ctx.zoom_factor() - 1.1).abs() < 1e-4);
    }
}

fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Ctrl+Shift+B folds the chat list away and back; the choice is part of the saved prefs.
#[test]
fn ctrl_shift_b_toggles_the_sidebar_and_updates_the_prefs() {
    for os in SYSTEMS {
        let (model, _commands) = model(3, 5);
        let mut bench = Bench::new(model, vec2(1000.0, 700.0));
        bench.ctx.set_os(os);
        frames(&mut bench, 2);
        assert!(!bench.app.prefs().sidebar_collapsed);
        let shortcut = || key_event(egui::Key::B, command(os) | egui::Modifiers::SHIFT);
        bench.run(vec![shortcut()]);
        frames(&mut bench, 2);
        assert!(bench.app.prefs().sidebar_collapsed);
        bench.run(vec![shortcut()]);
        frames(&mut bench, 2);
        assert!(!bench.app.prefs().sidebar_collapsed);
    }
}

/// Plain Ctrl+B in the focused composer makes the text bold and leaves the sidebar alone.
#[test]
fn ctrl_b_in_the_composer_is_bold_not_the_sidebar() {
    for os in SYSTEMS {
        let (model, commands) = model(3, 5);
        let mut bench = Bench::new(model, vec2(1000.0, 700.0));
        bench.ctx.set_os(os);
        open(&bench, "g:1");
        frames(&mut bench, 2);
        bench
            .ctx
            .memory_mut(|m| m.request_focus(crate::composer::input_id()));
        frames(&mut bench, 1);
        bench.run(vec![Event::Text("a ".into())]);
        bench.run(vec![key_event(egui::Key::B, command(os))]);
        bench.run(vec![Event::Text("bold".into())]);
        bench.run(vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
        frames(&mut bench, 2);
        assert!(
            !bench.app.prefs().sidebar_collapsed,
            "Ctrl+B is not the sidebar"
        );
        let styles = commands
            .try_iter()
            .find_map(|c| match c {
                Command::SendRich { text, .. } => Some(text.styles),
                _ => None,
            })
            .expect("a styled send");
        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0].kind, zalor_model::StyleKind::Bold);
        assert_eq!((styles[0].start, styles[0].len), (2, 4));
    }
}

/// Older history arriving above keeps the message the user is reading where it was.
#[test]
fn prepended_history_keeps_the_scroll_position() {
    let (model, _commands) = model(100, 200);
    let mut bench = Bench::new(model, vec2(1000.0, 700.0));
    open(&bench, "g:1");
    bench.settle(500);
    let wheel = |delta: f32| {
        vec![
            Event::PointerMoved(egui::pos2(700.0, 350.0)),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, delta),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    // Scroll up a few screens, away from the top, so no page is requested.
    for _ in 0..4 {
        bench.run(wheel(600.0));
    }
    // Let the smooth scrolling finish.
    bench.settle(500);
    let output = frames(&mut bench, 1);
    let probe = (100..300)
        .map(|i| format!("tin nhắn số {i}"))
        .find(|t| text_at(&output, t).is_some_and(|p| p.y > 200.0 && p.y < 500.0))
        .expect("a message mid-screen");
    let before = text_at(&output, &probe).unwrap();

    bench.app.model().lock().apply(ClientEvent::HistoryLoaded {
        conv: ConvId::new("g:1"),
        messages: (0..100).map(|i| message(i, "lan")).collect(),
        has_older: false,
    });
    bench.settle(500);
    let output = frames(&mut bench, 2);
    let after = text_at(&output, &probe).expect("still on screen");
    assert!(
        (after.y - before.y).abs() < 2.0,
        "{probe:?} moved from {before:?} to {after:?}"
    );

    // Scrolled up, a new message from someone else does not move the view...
    bench
        .app
        .model()
        .lock()
        .apply(ClientEvent::MessageReceived {
            conv: ConvId::new("g:1"),
            message: message(1000, "lan"),
        });
    let output = frames(&mut bench, 3);
    let still = text_at(&output, &probe).expect("still on screen");
    assert!((still.y - before.y).abs() < 2.0);
    assert!(!painted(&output, "tin nhắn số 1000"));
    // ...but one the user sends brings it to the bottom.
    let sent = bench.app.model().lock().state_mut().send_text(
        &ConvId::new("g:1"),
        "vừa gửi",
        Timestamp(1_800_000_000_000),
    );
    assert!(sent.is_some());
    let output = frames(&mut bench, 3);
    assert!(painted(&output, "vừa gửi"), "{:?}", texts(&output));
}

/// At the bottom, new messages keep the log pinned to the newest.
#[test]
fn new_messages_follow_when_at_the_bottom() {
    let (model, _commands) = model(0, 100);
    let mut bench = Bench::new(model, vec2(1000.0, 700.0));
    open(&bench, "g:1");
    bench.settle(500);
    assert!(painted(&frames(&mut bench, 1), "tin nhắn số 99"));
    for i in 0..3 {
        bench
            .app
            .model()
            .lock()
            .apply(ClientEvent::MessageReceived {
                conv: ConvId::new("g:1"),
                message: message(500 + i, "lan"),
            });
        let output = frames(&mut bench, 2);
        assert!(painted(&output, &format!("tin nhắn số {}", 500 + i)));
    }
}

/// A finger resting at `pos` for `held` frames of 1/60 s, then lifted: the events `egui-winit`
/// makes of an Android touch.
fn press_and_hold(bench: &mut Bench, pos: Pos2, held: usize) -> egui::FullOutput {
    let touch = |phase| Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    };
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![
        touch(egui::TouchPhase::Start),
        Event::PointerMoved(pos),
        button(true),
    ]);
    frames(bench, held);
    bench.run(vec![
        touch(egui::TouchPhase::End),
        button(false),
        Event::PointerGone,
    ]);
    frames(bench, 3)
}

/// Android has no right button: resting a finger opens the same menus (egui's long touch, at
/// the delay `platform/android.rs` sets).
#[test]
fn long_press_opens_the_context_menus() {
    for (open_conv, target, entry) in [
        (false, group_row(), "list.mark_unread"),
        (true, "tin nhắn số 9".to_owned(), "common.reply"),
    ] {
        let (model, _commands) = model(0, 10);
        let mut bench = Bench::new(model, vec2(400.0, 800.0));
        bench
            .ctx
            .options_mut(|o| o.input_options.max_click_duration = 0.5);
        if open_conv {
            open(&bench, "g:1");
        }
        let output = frames(&mut bench, 5);
        let pos = text_at(&output, &target)
            .unwrap_or_else(|| panic!("{target:?} not painted: {:?}", texts(&output)));
        let is_entry = |output: &egui::FullOutput| {
            texts(output)
                .iter()
                .any(|t| t.ends_with(crate::i18n::t(entry)))
        };
        assert!(!is_entry(&output), "{entry} before any press");
        // A short tap is not a right-click.
        let mut tap = Bench::new(self::model(0, 10).0, vec2(400.0, 800.0));
        if open_conv {
            open(&tap, "g:1");
        }
        frames(&mut tap, 5);
        assert!(!is_entry(&press_and_hold(&mut tap, pos, 6)), "tap: {entry}");
        let output = press_and_hold(&mut bench, pos, 45);
        assert!(is_entry(&output), "{entry}: {:?}", texts(&output));
    }
}

// --- Settings, account, login and the lock screen under a finger --------------------------------

/// The window sizes every screen has to work at.
const SIZES: [(f32, f32); 7] = [
    (320.0, 568.0),
    (360.0, 800.0),
    (800.0, 360.0),
    (768.0, 1024.0),
    (1280.0, 800.0),
    (2560.0, 1440.0),
    // 360x800 with a phone's large text (1.3), which leaves this many points.
    (277.0, 615.0),
];

/// The pressable things of an accessibility tree.
pub(crate) fn pressables(
    update: &egui::accesskit::TreeUpdate,
) -> impl Iterator<
    Item = (
        egui::accesskit::NodeId,
        &egui::accesskit::Node,
        egui::accesskit::Rect,
    ),
> {
    use egui::Role;
    update.nodes.iter().filter_map(|(id, node)| {
        let pressable = matches!(
            node.role(),
            Role::Button
                | Role::CheckBox
                | Role::RadioButton
                | Role::ComboBox
                | Role::Tab
                | Role::TextInput
                | Role::PasswordInput
        );
        node.bounds()
            .filter(|_| pressable)
            .map(|at| (*id, node, at))
    })
}

/// The widget's own box, cut off or not.
pub(crate) fn whole_rect(ctx: &egui::Context, node: egui::accesskit::NodeId) -> Option<egui::Rect> {
    // SAFETY: a node id is the value of the `egui::Id` it was made from.
    #[allow(unsafe_code, reason = "no memory safety involved: the id's entropy")]
    let id = (node.0 != 0).then(|| unsafe { egui::Id::from_high_entropy_bits(node.0) })?;
    Some(ctx.read_response(id)?.rect)
}

/// Where the widget behind an accessibility node can be pressed: its box less what the scroll
/// area or panel around it cuts away. `None` for a node that is no widget's, or out of view.
pub(crate) fn shown_rect(
    ctx: &egui::Context,
    node: egui::accesskit::NodeId,
) -> Option<(egui::LayerId, egui::Rect)> {
    // SAFETY: a node id is the value of the `egui::Id` it was made from.
    #[allow(unsafe_code, reason = "no memory safety involved: the id's entropy")]
    let id = (node.0 != 0).then(|| unsafe { egui::Id::from_high_entropy_bits(node.0) })?;
    let response = ctx.read_response(id)?;
    let at = response.interact_rect;
    at.is_positive().then_some((response.layer_id, at))
}

/// Turns the wheel over the middle and the sides of the window (a second list) in turn until everything in `update` that is above or
/// below it has been wholly on screen. Returns what never was.
fn out_of_reach(
    ctx: &egui::Context,
    size: egui::Vec2,
    mut update: egui::accesskit::TreeUpdate,
    screen: &mut dyn FnMut(&mut egui::Ui),
) -> Vec<String> {
    let mut reached = std::collections::HashSet::new();
    let mut waiting = std::collections::HashMap::new();
    let mut time = 1.0;
    for step in 0..=240 {
        for (id, node, at) in pressables(&update) {
            if at.y0 >= -0.5 && at.y1 <= f64::from(size.y) + 0.5 {
                reached.insert(id);
            } else {
                let name = node.label().unwrap_or_default();
                waiting.insert(id, format!("{:?} {name:?} {at:?}", node.role()));
            }
        }
        waiting.retain(|id, _| !reached.contains(id));
        if waiting.is_empty() || step == 240 {
            break;
        }
        // The last: a rail or other narrow column at the left edge.
        let across = [0.5, 0.1, 0.9, 30.0 / size.x.max(300.0)][step % 4];
        for frame in 0..4 {
            let events = (frame == 0).then(|| {
                [
                    egui::Event::PointerMoved(Pos2::new(size.x * across, size.y / 2.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -size.y / 5.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                        source: egui::MouseWheelSource::Wheel,
                    },
                ]
            });
            time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events: events.into_iter().flatten().collect(),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| screen(ui));
            output.textures_delta.clear();
            if let Some(next) = output.platform_output.accesskit_update {
                update = next;
            }
        }
    }
    waiting.into_values().collect()
}

/// Files whose main buttons may be below the fold of their dialog, and why.
pub(crate) const BELOW_THE_FOLD: &[(&str, &str)] = &[
    (
        "settings/settings_ui.rs",
        "a section's own button, down a settings page that is read by scrolling",
    ),
    (
        "components/gallery.rs",
        "samples on the developer page, which is read by scrolling",
    ),
];

/// What large text alone may push below the fold.
const LARGE_TEXT_BELOW_THE_FOLD: (&str, &str) = (
    "settings/dialogs.rs",
    "the Sync page's own button, on a page that is read by scrolling",
);

/// Draws `screen` in touch mode at every size and checks it: no words cut off or too faint
/// ([`crate::painted_checks`]), and of its pressable things that none lies over another, each is at least 44 pt
/// each way, none of them past a side of the window, and those above or below it reached by
/// scrolling, and a dialog's main buttons in view without it
/// ([`BELOW_THE_FOLD`] apart). Once with the modifier keys named as on
/// Linux and Windows, once as on macOS, whatever system the test runs on.
pub(crate) fn fits_a_finger(what: &str, screen: impl FnMut(&mut egui::Ui)) {
    let mut screen = screen;
    fits_a_finger_at(&SIZES, 1.0, what, &mut screen);
    // 360x800 with the largest system text: the zoom stops at 320 pt, the text grows on.
    fits_a_finger_at(&[(320.0, 711.0)], 2.0 / 1.125, what, &mut screen);
    // The smallest phone with large system text: nothing is left to zoom, all of it is text.
    fits_a_finger_at(&[(320.0, 568.0)], 1.5, what, &mut screen);
    fits_a_finger_at(&[(320.0, 568.0)], 2.0, what, &mut screen);
    crate::theme::set_text_scale(&egui::Context::default(), 1.0);
}

/// [`fits_a_finger`] at the given window sizes.
fn fits_a_finger_at(
    sizes: &[(f32, f32)],
    scale: f32,
    what: &str,
    screen: &mut dyn FnMut(&mut egui::Ui),
) {
    use egui::os::OperatingSystem::{Mac, Nix};
    for (os, (width, height)) in [Nix, Mac]
        .into_iter()
        .flat_map(|os| sizes.iter().map(move |s| (os, *s)))
    {
        let ctx = egui::Context::default();
        ctx.set_os(os);
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        crate::theme::set_text_scale(&ctx, scale);
        // The two passes share the themes out too: light on Linux, dark on macOS.
        if os == Mac {
            ctx.set_theme(egui::Theme::Dark);
        }
        ctx.enable_accesskit();
        crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
        let mut update = None;
        let mut shapes = Vec::new();
        for frame in 0..6 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                time: Some(f64::from(frame) / 10.0),
                ..Default::default()
            };
            crate::components::main_actions::clear();
            let mut output = ctx.run_ui(input, |ui| screen(ui));
            output.textures_delta.clear();
            update = output.platform_output.accesskit_update.or(update);
            shapes = output.shapes;
        }
        let window = egui::Rect::from_min_size(Pos2::ZERO, vec2(width, height));
        crate::screen_list::assert_drawn(what, &ctx);
        let mut exempt = BELOW_THE_FOLD.to_vec();
        if scale > 1.3 {
            exempt.push(LARGE_TEXT_BELOW_THE_FOLD);
        }
        let hidden = crate::components::main_actions::out_of_view(window, &exempt);
        assert!(
            hidden.is_empty(),
            "{what} {width}x{height} {os:?}: below the fold {hidden:?}"
        );
        let update = update.expect("an accessibility tree");
        let controls: Vec<(String, egui::LayerId, egui::Rect)> = pressables(&update)
            .filter_map(|(id, node, _)| {
                let name = node.label().unwrap_or_default().to_owned();
                let (layer, at) = shown_rect(&ctx, id)?;
                Some((name, layer, at))
            })
            .collect();
        let fields: Vec<egui::Rect> = pressables(&update)
            .filter(|(_, node, _)| {
                use egui::Role;
                matches!(node.role(), Role::TextInput | Role::PasswordInput)
            })
            .filter_map(|(id, ..)| Some(shown_rect(&ctx, id)?.1))
            .collect();
        let strips: Vec<egui::Rect> = ctx
            .data(|d| d.get_temp(egui::Id::unique(crate::components::tabs::STRIPS)))
            .unwrap_or_default();
        let mut scrolled = fields.clone();
        scrolled.extend(strips.iter().copied());
        let mut wrong = crate::painted_checks::cut_off(&shapes, window, &scrolled);
        wrong.extend(crate::painted_checks::faint(&shapes));
        wrong.extend(crate::painted_checks::crowded(&shapes, window));
        wrong.extend(crate::painted_checks::past_its_row(
            &shapes,
            &controls,
            |at| ctx.layer_id_at(at),
        ));
        wrong.extend(crate::painted_checks::overlapping(&controls));
        assert!(
            wrong.is_empty(),
            "{what} {width}x{height} {os:?}: {wrong:#?}"
        );
        let mut seen = 0;
        let tabs: std::collections::HashSet<egui::accesskit::NodeId> = ctx
            .data(|d| d.get_temp(egui::Id::unique(crate::components::tabs::STRIPS)))
            .unwrap_or_default();
        for (id, node, at) in pressables(&update) {
            let name = node.label().unwrap_or_default();
            seen += 1;
            let place = format!(
                "{what} {width}x{height} {os:?}: {:?} {name:?} {at:?}",
                node.role()
            );
            // Narrower than 320 is a phone zoomed by its text size: its points are larger.
            let least = if width < 320.0 { 43.5 / 1.3 } else { 43.5 };
            assert!(at.width() >= least && at.height() >= least, "{place}");
            // Unless it is a tab of a strip that scrolls sideways.
            let along = tabs.contains(&id);
            assert!(
                along || at.x0 >= -0.5 && at.x1 <= f64::from(width) + 0.5,
                "{place}"
            );
        }
        assert!(seen > 0, "{what} {width}x{height}: nothing to press");
        let lost = out_of_reach(&ctx, vec2(width, height), update, screen);
        assert!(
            lost.is_empty(),
            "{what} {width}x{height} {os:?}: scrolling does not reach {lost:?}"
        );
    }
}

#[test]
#[should_panic(expected = "scrolling does not reach")]
fn a_button_below_a_window_that_does_not_scroll_is_reported() {
    fits_a_finger("tall column", |ui| {
        ui.add_space(1100.0);
        ui.add_sized(vec2(100.0, 48.0), egui::Button::new("OK"));
    });
}

#[test]
#[should_panic(expected = "Beside")]
fn a_button_past_the_side_at_the_height_of_a_strip_is_reported() {
    let mut tab = 0;
    fits_a_finger("beside a strip", |ui| {
        let strip = ui.cursor().min;
        let tabs = [(0, "x", "One", false), (1, "x", "Two", false)];
        crate::components::tabs::show_scrolling(ui, "strip", &tabs, &mut tab);
        let past = egui::Rect::from_min_size(
            Pos2::new(ui.ctx().content_rect().max.x + 10.0, strip.y),
            vec2(60.0, 48.0),
        );
        ui.put(past, egui::Button::new("Beside"));
    });
}

#[test]
#[should_panic(expected = "below the fold")]
fn a_dialog_whose_main_button_scrolls_away_is_reported() {
    fits_a_finger("long dialog", |ui| {
        crate::modal::show(ui.ctx(), "long", "Long", 400.0, true, |ui| {
            ui.add_space(1100.0);
            crate::components::dialog::Footer::new("OK").show(ui)
        });
    });
}

pub(crate) fn signed_in_state() -> zalor_model::State {
    let mut state = zalor_model::State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Nguyễn Thị Minh Khai with a very long name".into(),
        phone: Some("0900000000".into()),
        avatar_url: None,
    }));
    state
}

/// A model signed in as [`signed_in_state`], for the dialogs that are drawn from it.
pub(crate) fn signed_in_model() -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    *model.lock().state_mut() = signed_in_state();
    (model, commands)
}

fn dialog_fits_a_finger(what: &str, open: Dialog) {
    let state = signed_in_state();
    let mut prefs = crate::app_prefs::AppPrefs::default();
    let backup = crate::backup_ui::BackupStatus::default();
    let storage = crate::StorageStatus::default();
    let mut page = crate::settings_ui::SettingsState::default();
    let mut dialog = Some(open);
    fits_a_finger(what, |ui| {
        let mut extra = crate::dialogs::DialogContext {
            video: &zalor_model::VideoFeed::new(),
            desktop: &crate::desktop_prefs::DesktopInfo::default(),
            prefs: &mut prefs,
            backup: &backup,
            storage: &storage,
            page: &mut page,
        };
        crate::dialogs::show(ui.ctx(), &mut dialog, &state, &mut extra);
    });
}

#[test]
fn the_settings_pages_work_under_a_finger_at_every_size() {
    for page in [
        Page::General,
        Page::Notifications,
        Page::Privacy,
        Page::Shortcuts,
        Page::Calls,
        Page::Storage,
        Page::Sync,
        Page::About,
    ] {
        dialog_fits_a_finger(&format!("{page:?}"), Dialog::Settings(page));
    }
}

#[test]
fn the_account_dialog_works_under_a_finger_at_every_size() {
    dialog_fits_a_finger("account", Dialog::Account);
}

#[test]
fn the_login_screen_works_under_a_finger_at_every_size() {
    let mut state = zalor_model::State::new();
    let _ = state.start_qr_login();
    let mut login = crate::login::LoginScreen::default();
    fits_a_finger("login", |ui| {
        login.show(ui, &state, Timestamp(0));
    });
    let _ = state.open_password_login();
    fits_a_finger("password", |ui| {
        login.show(ui, &state, Timestamp(0));
    });
}

#[test]
fn the_lock_screen_and_welcome_work_under_a_finger_at_every_size() {
    use zalor_model::app_lock::{LockEntry, LockStore, SALT_LEN};
    let state = signed_in_state();
    let entry = LockEntry::with_iterations("1234", [3; SALT_LEN], 20);
    let mut lock = crate::app_lock_ui::AppLock::new(&LockStore::default());
    fits_a_finger("lock", |ui| {
        lock.screen(ui, &state, Some(&entry));
    });
    fits_a_finger("welcome", crate::welcome::show);
    // The longest bar of a call behind the lock: a voice call with every button.
    let call = zalor_model::Call {
        call_id: Some(1),
        conv: zalor_model::ConvId::new("u:1"),
        peer: zalor_model::UserId::new("1"),
        peer_name: "Lan".into(),
        outgoing: true,
        video: false,
        phase: zalor_model::CallPhase::Connected,
        connected_at: Some(Timestamp(0)),
        muted: true,
        peer_muted: false,
        camera_on: false,
        peer_camera_on: false,
        held: false,
        peer_held: false,
        link: zalor_model::CallLink::default(),
        sharing: false,
        group: None,
    };
    fits_a_finger("lock call bar", |ui| {
        crate::call_bar::locked(ui, &call, Timestamp(65_000), true);
    });
    for sharing in [false, true] {
        let video = zalor_model::Call {
            video: true,
            camera_on: true,
            sharing,
            ..call.clone()
        };
        let entry = zalor_model::app_lock::LockEntry::with_iterations("1234", [3; 16], 20);
        let mut store = zalor_model::app_lock::LockStore::default();
        store.set("me", entry.clone());
        // The bar and the passcode under it, as the lock screen stacks them.
        let mut lock =
            crate::app_lock_ui::AppLock::new(&zalor_model::app_lock::LockStore::default());
        assert!(lock.lock_now("me", &store));
        fits_a_finger("lock screen in a video call", |ui| {
            crate::call_bar::locked(ui, &video, Timestamp(65_000), false);
            lock.screen(ui, &state, Some(&entry));
        });
    }
}

#[test]
fn the_muted_callers_card_works_under_a_finger_at_every_size() {
    let state = signed_in_state();
    let mut prefs = crate::app_prefs::AppPrefs::default();
    std::sync::Arc::make_mut(&mut prefs.muted_callers).insert("u:7".to_owned());
    fits_a_finger("muted callers", |ui| {
        crate::muted_callers_ui::show(ui, &mut prefs, &state);
    });
}

#[test]
fn the_profile_editor_works_under_a_finger_at_every_size() {
    let (model, _commands) = signed_in_model();
    let mut profile = crate::my_profile_ui::MyProfileUi::default();
    let mut asked = false;
    fits_a_finger("profile editor", |ui| {
        if !std::mem::replace(&mut asked, true) {
            crate::my_profile_ui::request(ui.ctx(), crate::my_profile_ui::Request::EditProfile);
        }
        profile.show(ui.ctx(), &mut model.lock());
        // Each size has its own context.
        asked = ui.ctx().cumulative_frame_nr() < 5;
    });
}

/// Conversation details: a page on a phone, a drawer on a tablet, docked on a desktop. It
/// stays open across the first two, and Back counts it as one level.
#[test]
fn details_follow_the_window_width() {
    let (model, _commands) = model(0, 3);
    let mut bench = Bench::new(model, vec2(360.0, 740.0));
    open(&bench, "g:1");
    let output = frames(&mut bench, 2);
    let closed = bench.app.back_depth(&bench.ctx);
    let pos = last_text_at(&output, icons::SIDEBAR_SIMPLE).expect("header toggle");
    let output = click_at(&mut bench, pos);
    assert!(painted(&output, "Group Info"), "{:?}", texts(&output));
    assert_eq!(bench.app.back_depth(&bench.ctx), closed + 1);
    for width in [719.0, 720.0, 1179.0, 700.0] {
        bench.size = vec2(width, 740.0);
        let output = frames(&mut bench, 3);
        let title = text_at(&output, "Group Info").expect("still open");
        let page = width < 720.0;
        assert_eq!(painted(&output, icons::CARET_LEFT), page, "{width}");
        assert!(
            page || title.x > width - crate::info_panel::WIDTH,
            "{width}"
        );
    }
    assert_eq!(bench.app.back(&bench.ctx), crate::app::Back::Done);
    let output = frames(&mut bench, 4);
    assert!(!painted(&output, "Group Info"));
    assert_eq!(bench.app.back_depth(&bench.ctx), closed);
}

/// Whether the header's title, the one painted text equal to `name` right of the chat list, is
/// whole.
fn header_title_is_whole(output: &egui::FullOutput, name: &str) -> bool {
    fn walk(shape: &egui::Shape, name: &str, out: &mut Vec<(f32, f32, bool)>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == name => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                out.push((rect.center().y, rect.min.x, t.galley.elided));
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, name, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for s in &output.shapes {
        walk(&s.shape, name, &mut found);
    }
    let header = found
        .into_iter()
        .filter(|(y, ..)| *y < crate::conversation::HEADER_HEIGHT)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or_else(|| panic!("no header title: {:?}", texts(output)));
    !header.2
}

/// With the chat list beside it, the header gives the name its room first; the buttons that do
/// not fit are in "More".
#[test]
fn a_header_beside_the_chat_list_keeps_a_whole_vietnamese_name() {
    const NAME: &str = "Nguyễn Thị Minh Khai";
    for width in [720.0, 768.0, 1024.0] {
        for touch in [false, true] {
            for group in [false, true] {
                let (model, _commands) = model(0, 0);
                let (id, kind) = if group {
                    ("g:2", ConversationKind::Group { member_count: 7 })
                } else {
                    let peer = UserId::new("khai");
                    ("u:khai", ConversationKind::Direct { peer })
                };
                model
                    .lock()
                    .apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                        ConvId::new(id),
                        kind,
                        NAME,
                    )]));
                let mut bench = Bench::new(model, vec2(width, 800.0));
                if touch {
                    crate::input_mode::set(&bench.ctx, crate::input_mode::InputMode::Touch);
                }
                open(&bench, id);
                let output = frames(&mut bench, 4);
                assert!(
                    header_title_is_whole(&output, NAME),
                    "{width} touch {touch} group {group}"
                );
            }
        }
    }
}

/// A larger system font on a phone held sideways leaves less height than any other size here:
/// 320 points, from a 360 dp phone (`platform::system_config`).
#[test]
fn a_phone_with_a_large_font_held_sideways_still_works() {
    const SIDEWAYS: [(f32, f32); 2] = [(568.0, 320.0), (669.0, 320.0)];
    let state = signed_in_state();
    let mut prefs = crate::app_prefs::AppPrefs::default();
    let backup = crate::backup_ui::BackupStatus::default();
    let storage = crate::StorageStatus::default();
    let mut page = crate::settings_ui::SettingsState::default();
    for open in [Dialog::Settings(Page::General), Dialog::Account] {
        let what = format!("{open:?}");
        let mut dialog = Some(open);
        fits_a_finger_at(&SIDEWAYS, 2.0 / 1.125, &what, &mut |ui: &mut egui::Ui| {
            let mut extra = crate::dialogs::DialogContext {
                video: &zalor_model::VideoFeed::new(),
                desktop: &crate::desktop_prefs::DesktopInfo::default(),
                prefs: &mut prefs,
                backup: &backup,
                storage: &storage,
                page: &mut page,
            };
            crate::dialogs::show(ui.ctx(), &mut dialog, &state, &mut extra);
        });
    }
    let mut signing_in = zalor_model::State::new();
    let _ = signing_in.start_qr_login();
    let mut login = crate::login::LoginScreen::default();
    fits_a_finger_at(&SIDEWAYS, 2.0 / 1.125, "login", &mut |ui: &mut egui::Ui| {
        login.show(ui, &signing_in, Timestamp(0));
    });
}

/// The lock screen of a damaged lock: no passcode field, the whole explanation, and "Log out".
#[test]
fn a_damaged_app_lock_explains_itself_at_every_size() {
    use zalor_model::app_lock::LockEntry;
    let state = signed_in_state();
    let entry = LockEntry::unreadable();
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::with_lang(lang, || {
            let mut lock =
                crate::app_lock_ui::AppLock::new(&zalor_model::app_lock::LockStore::default());
            let screen = |ui: &mut egui::Ui| {
                lock.screen(ui, &state, Some(&entry));
            };
            fits_a_finger("damaged lock", screen);
            for (width, height) in SIZES {
                let ctx = egui::Context::default();
                crate::fonts::install(&ctx);
                crate::theme::apply(&ctx);
                crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
                let mut painted = Vec::new();
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            Pos2::ZERO,
                            vec2(width, height),
                        )),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        lock.screen(ui, &state, Some(&entry));
                    });
                    output.textures_delta.clear();
                    painted = texts(&output);
                }
                for key in [
                    "applock.damaged_title",
                    "applock.damaged_body",
                    "applock.damaged_removes",
                    "applock.logout",
                ] {
                    let want = crate::i18n::t(key);
                    assert!(painted.iter().any(|t| t == want), "{width}x{height}: {key}");
                }
                for key in ["applock.ph_unlock", "applock.unlock", "applock.wrong"] {
                    let gone = crate::i18n::t(key);
                    assert!(
                        !painted.iter().any(|t| t == gone),
                        "{width}x{height}: {key}"
                    );
                }
            }
        });
    }
}

#[test]
fn starred_messages_and_search_results_take_their_height_from_the_text() {
    let mut state = signed_in_state();
    let conv = zalor_model::ConvId::new("u:starred");
    state.apply(zalor_model::ClientEvent::ConversationsLoaded(vec![
        zalor_model::Conversation::new(
            conv.clone(),
            zalor_model::ConversationKind::Direct {
                peer: zalor_model::UserId::new("2"),
            },
            "Nguyễn Thị Phương Thảo",
        ),
    ]));
    state.apply(zalor_model::ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: vec![zalor_model::IncomingMessage {
            server_id: zalor_model::MsgId::new("1"),
            local_id: None,
            sender: zalor_model::UserId::new("2"),
            ts: Timestamp(1),
            body: zalor_model::MessageBody::Text(
                "Hẹn gặp bạn ở quán cũ lúc bảy giờ nhé, nhớ mang theo quyển sách đỏ".into(),
            ),
            reactions: zalor_model::Reactions::default(),
        }],
        has_older: false,
    });
    let uid = state
        .messages(&conv)
        .and_then(|log| log.iter().next())
        .map(|m| m.uid);
    assert!(state.set_starred(&conv, uid.expect("loaded"), true, Timestamp(2)));
    let mut starred = crate::starred_list::StarredList::default();
    fits_a_finger("starred", |ui| {
        starred.show(ui, &state);
    });
    let results = zalor_model::search::search(&state, "quán");
    let mut search = crate::search_panel::SearchPanel::default();
    fits_a_finger("search results", |ui| {
        let (told, keys) = Default::default();
        search.show(ui, &state, &results, &told, keys);
    });
}

#[test]
fn the_shortcuts_dialog_fits_a_finger() {
    dialog_fits_a_finger("zalor-shortcuts", Dialog::Shortcuts);
}
