//! Every menu a screen can open, through the checks of `fits_a_finger`. Nothing is named: each
//! control of the screen is clicked and right-clicked, and whatever opens is checked, so a new
//! menu of a screen that is here is checked with it. [`MENUS`] is compared with the code.

use std::collections::BTreeSet;
use std::path::Path;

use egui::{Event, PointerButton, Pos2, Rect, vec2};

use crate::responsive_tests::{pressables, shown_rect, whole_rect};
use crate::screen_list::sources;

/// The places in the code that open a menu: the file, how many it has, and the test that opens
/// them. A new one fails [`every_menu_in_the_code_is_listed`] until it is here.
const MENUS: &[(&str, usize, &str)] = &[
    ("account/catalog_ui.rs", 1, "the_menu_of_a_catalog_fits"),
    ("attach/editor.rs", 1, "the_menus_of_the_photo_editor_fit"),
    ("calls/call_bar.rs", 1, "the_output_menu_of_a_call_fits"),
    ("calls/video_view.rs", 2, "the_menus_of_the_video_view_fit"),
    (
        "calls/video_view/stage.rs",
        1,
        "the_menus_of_the_video_view_fit",
    ),
    (
        "chats/chat_list/folder.rs",
        2,
        "the_menus_of_the_chat_folders_fit",
    ),
    (
        "chats/chat_list/rows.rs",
        3,
        "the_menus_of_the_chat_list_fit",
    ),
    ("chats/chat_select.rs", 1, "the_menus_of_selected_chats_fit"),
    ("chats/noti_center.rs", 1, "the_row_menu_fits"),
    ("chats/rail.rs", 1, "the_menus_of_the_main_window_fit"),
    ("chats/starred_list.rs", 1, "the_row_menu_fits"),
    ("contacts/mod.rs", 1, "the_menu_of_a_friend_fits"),
    (
        "conversation/composer/format.rs",
        2,
        "the_menus_of_the_format_bar_fit",
    ),
    (
        "conversation/composer/show.rs",
        2,
        "the_menus_of_the_main_window_fit",
    ),
    (
        "conversation/composer/toolbar.rs",
        5,
        "the_menus_of_the_main_window_fit",
    ),
    (
        "conversation/info_panel.rs",
        1,
        "the_menus_of_the_main_window_fit",
    ),
    ("conversation/mod.rs", 1, "the_menus_of_the_main_window_fit"),
    ("conversation/pin_banner.rs", 1, "the_menus_of_the_pins_fit"),
    ("gallery/grid.rs", 1, "the_menus_of_the_gallery_fit"),
    (
        "groups/group_admin/members.rs",
        1,
        "the_menus_of_the_members_fit",
    ),
    (
        "groups/group_admin/storage/items.rs",
        4,
        "the_menus_of_the_shared_storage_fit",
    ),
    (
        "groups/group_tools/poll_form.rs",
        1,
        "the_menus_of_the_poll_form_fit",
    ),
    ("groups/todo_ui.rs", 1, "the_menus_of_the_to_do_board_fit"),
    (
        "groups/todo_ui/agenda.rs",
        1,
        "the_menus_of_the_to_do_board_fit",
    ),
    (
        "messages/message_log/hover.rs",
        2,
        "every_messages_menu_fits",
    ),
    (
        "search/search_filter_ui.rs",
        1,
        "the_menus_of_the_search_filters_fit",
    ),
    (
        "stickers/emoji_picker/mod.rs",
        1,
        "the_menus_of_the_emoji_picker_fit",
    ),
];

/// A window, and whether it is used with a finger.
/// Width, height, whether a finger is used, and what the system's large text makes of a word.
const WINDOWS: [(f32, f32, bool, f32); 4] = [
    (320.0, 568.0, true, 1.0),
    (320.0, 568.0, true, 2.0),
    (360.0, 800.0, true, 1.0),
    (1280.0, 800.0, false, 1.0),
];

struct Frames {
    ctx: egui::Context,
    size: egui::Vec2,
    time: f64,
}

impl Frames {
    fn new(width: f32, height: f32, finger: bool, text: f32, dark: bool) -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        if dark {
            ctx.set_theme(egui::Theme::Dark);
        }
        ctx.enable_accesskit();
        crate::layout::set_system_text_rest(&ctx, text);
        if finger {
            crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
        }
        Self {
            ctx,
            size: vec2(width, height),
            time: 0.0,
        }
    }

    fn run(
        &mut self,
        events: Vec<Event>,
        screen: &mut dyn FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        self.time += 0.2;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| screen(ui));
        output.textures_delta.clear();
        output
    }

    /// The screen at its top, or wheeled down to its end.
    fn shown(&mut self, scroll: bool, screen: &mut dyn FnMut(&mut egui::Ui)) -> egui::FullOutput {
        let output = self.settle(screen);
        if !scroll {
            return output;
        }
        let wheel = vec![
            Event::PointerMoved((self.size / 2.0).to_pos2()),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -4.0 * self.size.y),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            },
        ];
        self.run(wheel, screen);
        for _ in 0..8 {
            self.run(Vec::new(), screen);
        }
        self.settle(screen)
    }

    fn settle(&mut self, screen: &mut dyn FnMut(&mut egui::Ui)) -> egui::FullOutput {
        for _ in 0..3 {
            self.run(Vec::new(), screen);
        }
        self.run(Vec::new(), screen)
    }
}

/// A share of what [`menus_fit`] tries: one of [`WINDOWS`], and every `parts`-th control of
/// its screen from the `part`-th on.
#[derive(Clone, Copy)]
pub(crate) struct Piece {
    window: usize,
    part: usize,
    parts: usize,
}

impl Piece {
    /// Whether its window is used with a mouse.
    fn is_desktop(self) -> bool {
        !WINDOWS[self.window].2
    }
}

/// All of what [`menus_fit`] tries, each window's controls dealt into `parts`.
pub(crate) fn pieces(parts: usize) -> impl Iterator<Item = Piece> {
    (0..WINDOWS.len()).flat_map(move |window| {
        (0..parts).map(move |part| Piece {
            window,
            part,
            parts,
        })
    })
}

/// Opens every menu of `screen` and checks it; at least `least` different ones must open at
/// each size. `make` builds the screen anew, as each click is tried on a fresh one.
pub(crate) fn menus_fit<S: FnMut(&mut egui::Ui)>(
    what: &str,
    least: usize,
    make: impl FnMut() -> S,
) -> BTreeSet<String> {
    menus_fit_in(what, least, make, pieces(1))
}

/// [`menus_fit`] of some of its [`pieces`]; `least` holds for each of them.
pub(crate) fn menus_fit_in<S: FnMut(&mut egui::Ui)>(
    what: &str,
    least: usize,
    mut make: impl FnMut() -> S,
    pieces: impl IntoIterator<Item = Piece>,
) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for piece in pieces {
        let i = piece.window;
        let (width, height, finger, text) = WINDOWS[i];
        let dark = i % 2 == 1;
        let mut opened = BTreeSet::new();
        // What is below the fold is tried too, where the top of the screen has too few.
        for scroll in [false, true] {
            if scroll && opened.len() >= least {
                break;
            }
            let mut first = Frames::new(width, height, finger, text, dark);
            let output = first.shown(scroll, &mut make());
            let update = output
                .platform_output
                .accesskit_update
                .clone()
                .expect("a tree");
            let places: Vec<Pos2> = pressables(&update)
                .filter_map(|(id, ..)| Some(shown_rect(&first.ctx, id)?.1.center()))
                .collect();
            // What is on a layer of its own before any click (a dialog, say) is not a menu.
            let below: Vec<egui::LayerId> = pressables(&update)
                .filter_map(|(id, ..)| Some(shown_rect(&first.ctx, id)?.0))
                .collect();
            // A tab row that goes on past the edge, say, is the screen's and not the menu's.
            let before = painted(Rect::from_min_size(Pos2::ZERO, first.size), &output);
            for at in places.into_iter().skip(piece.part).step_by(piece.parts) {
                for button in [PointerButton::Primary, PointerButton::Secondary] {
                    let mut frames = Frames::new(width, height, finger, text, dark);
                    let mut screen = make();
                    frames.shown(scroll, &mut screen);
                    // A finger's events come with their touch events, which keep the touch layout.
                    let press = |pressed| {
                        let mut events = vec![
                            Event::PointerMoved(at),
                            Event::PointerButton {
                                pos: at,
                                button,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ];
                        if finger {
                            events.push(Event::Touch {
                                device_id: egui::TouchDeviceId(0),
                                id: egui::TouchId(1),
                                phase: if pressed {
                                    egui::TouchPhase::Start
                                } else {
                                    egui::TouchPhase::End
                                },
                                pos: at,
                                force: None,
                            });
                        }
                        events
                    };
                    frames.run(press(true), &mut screen);
                    frames.run(press(false), &mut screen);
                    let output = frames.settle(&mut screen);
                    if egui::Popup::is_any_open(&frames.ctx) {
                        let place = format!("{what} {width}x{height}, menu at {at:?}");
                        opened.insert(check(&place, &frames, finger, (&below, &before), &output));
                    }
                }
            }
            assert!(
                // With large text a button may sit mid-page, which only the two ends are tried
                // of: what does open is checked, reaching it is `fits_a_finger`'s to check.
                opened.len() >= least || text > 1.0,
                "{what} {width}x{height}: {} menus opened, {least} expected: {opened:#?}; on the screen: {:?}",
                opened.len(),
                crate::test_support::texts(&output)
            );
        }
        all.extend(opened);
        crate::theme::set_text_scale(&egui::Context::default(), 1.0);
    }
    all
}

/// What is painted cut off or too faint to read.
fn painted(window: Rect, output: &egui::FullOutput) -> Vec<String> {
    let mut wrong = crate::painted_checks::cut_off(&output.shapes, window, &[]);
    wrong.extend(crate::painted_checks::faint(&output.shapes));
    wrong
}

/// The open menu's faults, if any; returns the names of its entries.
fn check(
    place: &str,
    frames: &Frames,
    finger: bool,
    (below, before): (&[egui::LayerId], &[String]),
    output: &egui::FullOutput,
) -> String {
    let window = Rect::from_min_size(Pos2::ZERO, frames.size);
    let update = output
        .platform_output
        .accesskit_update
        .clone()
        .expect("a tree");
    let entries: Vec<(String, egui::LayerId, Rect)> = pressables(&update)
        .filter_map(|(id, node, _)| {
            let (layer, at) = shown_rect(&frames.ctx, id)?;
            (layer.order == egui::Order::Foreground && !below.contains(&layer))
                .then(|| (node.label().unwrap_or_default().to_owned(), layer, at))
        })
        .collect();
    let mut wrong = painted(window, output);
    wrong.retain(|fault| !before.contains(fault));
    wrong.extend(crate::painted_checks::overlapping(&entries));
    // The size of the whole control: a list cuts its last row off, and scrolls to it.
    let whole: std::collections::BTreeMap<String, Rect> = pressables(&update)
        .filter_map(|(id, node, _)| {
            let at = whole_rect(&frames.ctx, id)?;
            Some((node.label().unwrap_or_default().to_owned(), at))
        })
        .collect();
    for (name, _, at) in &entries {
        let full = whole.get(name).copied().unwrap_or(*at);
        if finger && (full.width() < 43.5 || full.height() < 43.5) {
            wrong.push(format!("{name:?} is too small for a finger: {at:?}"));
        }
        if !window.expand(0.5).contains_rect(*at) {
            wrong.push(format!("{name:?} runs off the window: {at:?}"));
        }
    }
    assert!(wrong.is_empty(), "{place}: {wrong:#?}");
    assert!(!entries.is_empty(), "{place}: a menu with no entries");
    entries
        .iter()
        .map(|(name, ..)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// One of the menus that opened has an entry named `words`.
pub(crate) fn assert_opens(menus: &BTreeSet<String>, words: &str) {
    assert!(
        menus.iter().any(|menu| menu.contains(words)),
        "no menu with {words:?}: {menus:#?}"
    );
}

/// How a menu is opened in the code.
const OPENERS: [&str; 5] = [
    ".context_menu(",
    "Popup::menu(",
    "Popup::from_response(",
    ".menu_button(",
    "MenuButton::new(",
];

/// `code` up to the test module written out at its end; `mod tests;` is only a line of it. Fails
/// where more than test modules follows, as that would be left unread.
fn before_tests<'a>(file: &str, code: &'a str) -> &'a str {
    let cut = code.match_indices("#[cfg(test)]\n").find(|(at, _)| {
        let item = code[*at..].lines().find(|line| !line.starts_with("#["));
        item.is_some_and(|line| {
            (line.starts_with("mod ") || line.starts_with("pub(crate) mod ")) && line.ends_with('{')
        })
    });
    let Some((at, _)) = cut else { return code };
    // At the left margin: only what opens and closes test modules.
    let unread = code[at..].lines().find(|line| {
        [
            "fn ",
            "pub fn ",
            "impl",
            "struct ",
            "enum ",
            "pub struct ",
            "pub(crate) fn ",
            "pub(super) fn ",
        ]
        .iter()
        .any(|item| line.starts_with(item))
    });
    assert_eq!(
        unread, None,
        "{file}: more than tests after its first test module"
    );
    &code[..at]
}

#[test]
fn only_a_test_module_written_out_ends_what_is_read() {
    let declared = "#[cfg(test)]\nmod tests;\nfn menu() {}\n";
    assert_eq!(before_tests("a.rs", declared), declared);
    let inline = "fn menu() {}\n#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    fn t() {}\n}\n";
    assert_eq!(before_tests("a.rs", inline), "fn menu() {}\n");
}

#[test]
#[should_panic(expected = "more than tests")]
fn code_after_a_test_module_is_not_skipped() {
    before_tests("a.rs", "#[cfg(test)]\nmod tests {\n}\nfn menu() {}\n");
}

#[test]
#[should_panic(expected = "a menu with no entries")]
fn a_popup_with_nothing_to_choose_is_not_a_menu() {
    menus_fit("empty popup", 1, || {
        |ui: &mut egui::Ui| {
            let more = ui.add_sized(vec2(100.0, 48.0), egui::Button::new("More"));
            egui::Popup::menu(&more).show(|ui| {
                ui.label("Nothing here");
            });
        }
    });
}

#[test]
fn every_menu_in_the_code_is_listed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = Vec::new();
    sources(&root, &root, &mut all);
    let mut in_code = Vec::new();
    for (file, code) in &all {
        // The components' own are opened by the screens that use them.
        if file.starts_with("components/") || file.contains("tests") {
            continue;
        }
        let code = before_tests(file, code);
        let count = OPENERS
            .iter()
            .map(|o| code.matches(o).count())
            .sum::<usize>();
        if count > 0 {
            in_code.push((file.as_str(), count));
        }
    }
    in_code.sort_unstable();
    let listed: Vec<(&str, usize)> = MENUS.iter().map(|(f, n, _)| (*f, *n)).collect();
    assert_eq!(in_code, listed, "menus in the code differ from the list");
    for (_, _, test) in MENUS {
        let named = format!("fn {test}(");
        assert!(
            all.iter().any(|(_, code)| code.contains(&named)),
            "no test {test}"
        );
    }
}

#[test]
fn the_menus_of_the_main_window_fit() {
    let menus = menus_fit("chat", 2, || {
        let (model, _commands) = crate::test_support::chats();
        {
            let mut core = model.lock();
            let commands = core
                .state_mut()
                .open_conversation(&zalor_model::ConvId::new("g:1"));
            core.dispatch_all(commands);
        }
        let mut app = crate::app::UiApp::new(model);
        move |ui: &mut egui::Ui| app.draw(ui)
    });
    // The composer's, the header's and the rail's Tools.
    for words in ["Create poll", "Add members", "Auto reply"] {
        assert_opens(&menus, words);
    }
}

#[test]
fn the_menus_of_the_chat_list_fit() {
    let menus = menus_fit("chat list", 1, || {
        let (model, _commands) = crate::test_support::chats();
        let mut app = crate::app::UiApp::new(model);
        move |ui: &mut egui::Ui| app.draw(ui)
    });
    assert_opens(&menus, "Pin conversation");
}
#[test]
fn the_menus_of_the_gallery_fit() {
    use zalor_model::gallery::{GalleryEvent, GalleryIndex, GalleryItem, GalleryKind};
    // None under a finger, where a long press selects.
    let menus = menus_fit("gallery", 0, || {
        let (model, commands) = crate::test_support::chats();
        {
            let mut core = model.lock();
            let _asked = core.state_mut().open_gallery();
            let item = GalleryItem {
                conv: zalor_model::ConvId::new("g:1"),
                msg: zalor_model::MsgId::new("p"),
                part: 0,
                sender: zalor_model::UserId::new("me"),
                ts: zalor_model::Timestamp(1_700_000_000_000),
                kind: GalleryKind::Link,
                name: String::new(),
                url: "https://example.com/bai-viet".into(),
                thumb: None,
                full: None,
                size: 0,
                ttl: 0,
            };
            let index = Box::new(GalleryIndex::from_items(vec![item]));
            core.apply(zalor_model::ClientEvent::Gallery(GalleryEvent::Loaded {
                index,
                truncated: false,
            }));
        }
        let mut app = crate::app::UiApp::new(model);
        app.section = crate::rail::Section::Gallery;
        move |ui: &mut egui::Ui| {
            let _kept = &commands;
            app.draw(ui);
        }
    });
    assert_opens(&menus, "Show in chat");
}

/// A test for each of the rail's sections; the match stops compiling when a section is added.
macro_rules! sections {
    ($($test:ident: $section:ident,)+) => {
        mod every_section_of_the_main_window_fits {
            use crate::rail::Section;

            const _: fn(Section) = |section| match section {
                $(Section::$section => (),)+
            };

            $(
                #[test]
                fn $test() {
                    super::every_section_of_the_main_window_fits(Section::$section);
                }
            )+
        }
    };
}

sections! {
    messages: Messages,
    contacts: Contacts,
    starred: Starred,
    cloud: Cloud,
    gallery: Gallery,
    to_do: Todo,
}

/// The main window on one of the rail's sections: the screen itself and its menus.
fn every_section_of_the_main_window_fits(section: crate::rail::Section) {
    use crate::rail::Section;
    {
        let what = match section {
            Section::Messages => "messages section",
            Section::Contacts => "contacts section",
            Section::Starred => "starred section",
            Section::Cloud => "cloud section",
            Section::Gallery => "gallery section",
            Section::Todo => "to-do section",
        };
        let make = || {
            let (model, commands) = crate::test_support::chats();
            {
                // Something to have a menu in the Starred section.
                let mut core = model.lock();
                let conv = zalor_model::ConvId::new("g:1");
                let state = core.state_mut();
                let uid = state.messages(&conv).and_then(|w| w.last()).map(|m| m.uid);
                let at = zalor_model::Timestamp(1_700_000_000_000);
                assert!(state.set_starred(&conv, uid.expect("a message"), true, at));
            }
            let mut app = crate::app::UiApp::new(model);
            app.section = section;
            move |ui: &mut egui::Ui| {
                let _kept = &commands;
                app.draw(ui);
            }
        };
        crate::responsive_tests::fits_a_finger(what, make());
        // The gallery's tiles have no menu under a finger and none before a picture is there.
        menus_fit(what, usize::from(section != Section::Gallery), make);
    }
}

#[test]
fn the_menus_of_the_photo_editor_fit() {
    let menus = menus_fit("photo editor", 1, || {
        let image = image::RgbaImage::new(400, 300);
        let mut editor = crate::attach::editor::EditorDialog::new(image);
        move |ui: &mut egui::Ui| {
            editor.show(ui.ctx(), "Send");
        }
    });
    assert_opens(&menus, "Sepia");
}

#[test]
fn the_menus_of_the_to_do_board_fit() {
    let menus = menus_fit("to-do", 1, || {
        let (model, commands) = crate::test_support::chats();
        let mut app = crate::app::UiApp::new(model);
        app.section = crate::rail::Section::Todo;
        move |ui: &mut egui::Ui| {
            let _kept = &commands;
            app.draw(ui);
        }
    });
    assert_opens(&menus, "Next 7 days");
}

/// The main window with g:1 open, after `events`, set up by `set`.
fn app_with(
    events: &[zalor_model::ClientEvent],
    set: fn(&mut crate::app::UiApp),
) -> impl FnMut(&mut egui::Ui) + use<> {
    let (model, commands) = crate::test_support::chats();
    {
        let mut core = model.lock();
        for event in events {
            core.apply(event.clone());
        }
        let follow = core
            .state_mut()
            .open_conversation(&zalor_model::ConvId::new("g:1"));
        core.dispatch_all(follow);
    }
    let mut app = crate::app::UiApp::new(model);
    set(&mut app);
    move |ui| {
        let _kept = &commands;
        app.draw(ui);
    }
}

#[test]
fn the_menus_of_selected_chats_fit() {
    let menus = menus_fit("selected chats", 1, || {
        app_with(&[], |app| {
            app.chat_list
                .start_selection(zalor_model::ConvId::new("u:2"));
        })
    });
    assert!(menus.len() > 1, "{menus:#?}");
    assert_opens(&menus, "For 1 hour");
}

crate::test_support::shards!(the_menus_of_the_chat_folders_fit:
    shard_0 shard_1 shard_2 shard_3 shard_4 shard_5 shard_6 shard_7);

fn the_menus_of_the_chat_folders_fit(shard: usize, count: usize) {
    let mut official = zalor_model::Conversation::new(
        zalor_model::ConvId::new("u:9"),
        zalor_model::ConversationKind::Direct {
            peer: zalor_model::UserId::new("9"),
        },
        "Official account",
    );
    official.special = zalor_model::SpecialChat::Official { verified: true };
    official.unread = 1;
    let events = [zalor_model::ClientEvent::ConversationsLoaded(vec![
        official,
    ])];
    // The folder's row, and the folder opened.
    let cases = [false, true]
        .into_iter()
        .flat_map(|open| pieces(1).map(move |piece| (open, piece)));
    for (open, piece) in cases.skip(shard).step_by(count) {
        let make = || {
            let set: fn(&mut crate::app::UiApp) = if open {
                |app| app.chat_list.open_media_box()
            } else {
                |_| {}
            };
            app_with(&events, set)
        };
        let menus = menus_fit_in("chat folders", 1, make, [piece]);
        // The small windows do not all get as far as this one.
        if piece.is_desktop() {
            assert_opens(&menus, "Turn off Media Box");
        }
    }
}

#[test]
fn the_menus_of_the_pins_fit() {
    let events = [zalor_model::ClientEvent::PinsLoaded {
        conv: zalor_model::ConvId::new("g:1"),
        pins: vec![zalor_model::PinnedMessage {
            msg: zalor_model::MsgId::new("m1"),
            sender: zalor_model::UserId::new("2"),
            sender_name: "An".into(),
            preview: "Lunch at noon".into(),
            ts: zalor_model::Timestamp(1_700_000_000_000),
            pinned_at: zalor_model::Timestamp(0),
            pinned_by: None,
            picture: None,
        }],
    }];
    let menus = menus_fit("pins", 1, || app_with(&events, |_| {}));
    assert_opens(&menus, "Unpin");
}
