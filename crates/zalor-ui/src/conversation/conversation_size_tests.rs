//! The conversation screen at phone, tablet and desktop sizes, with a mouse and with a finger.

use egui::{Event, Pos2, Rect, vec2};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
    MsgId, State, Timestamp, UserId,
};

use super::{Chrome, ConversationAction, ConversationView};
use crate::i18n::t;
use crate::input_mode::{self, InputMode};
use crate::responsive_tests::{SYSTEMS, command};
use crate::snapshot_tests::{Canvas, Textures};
use crate::{icons, layout};

const SIZES: [(f32, f32); 6] = [
    (2560.0, 1440.0),
    (320.0, 568.0),
    (360.0, 800.0),
    (800.0, 360.0),
    (768.0, 1024.0),
    (1280.0, 800.0),
];

struct Screen {
    ctx: egui::Context,
    view: ConversationView,
    state: State,
    conv: ConvId,
    size: egui::Vec2,
    touch: bool,
    actions: Vec<ConversationAction>,
    last: Vec<egui::epaint::ClippedShape>,
    textures: Textures,
}

impl Screen {
    fn new((width, height): (f32, f32), touch: bool, group: bool) -> Self {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("c");
        let kind = if group {
            ConversationKind::Group { member_count: 12 }
        } else {
            ConversationKind::Direct {
                peer: UserId::new("lan"),
            }
        };
        state.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            kind,
            "A conversation with a rather long name indeed",
        )]));
        let _ = state.open_conversation(&conv);
        state.apply(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: vec![IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Text("xin chào".into()),
                reactions: zalor_model::Reactions::default(),
            }],
            has_older: false,
        });
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        if touch {
            input_mode::set(&ctx, InputMode::Touch);
        }
        let mut screen = Self {
            ctx,
            view: ConversationView::default(),
            state,
            conv,
            size: vec2(width, height),
            touch,
            actions: Vec::new(),
            last: Vec::new(),
            textures: Textures::default(),
        };
        screen.frames(4);
        screen
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        let chrome = Chrome {
            back: self.size.x < layout::NARROW_BELOW,
            compact: self.size.x < layout::NARROW_BELOW,
            ..Chrome::default()
        };
        let (view, state, conv, actions) =
            (&mut self.view, &self.state, &self.conv, &mut self.actions);
        let mut out = self.ctx.run_ui(input, |ui| {
            actions.extend(view.show(ui, state, conv, chrome));
        });
        self.textures.apply(
            out.textures_delta
                .set
                .iter()
                .map(|(id, ds)| (id, ds.as_slice())),
        );
        out.textures_delta.clear();
        self.last = out.shapes;
    }

    /// Writes the last frame to `ZALOR_SNAPSHOT_DIR`, when that is set.
    fn save(&self, name: &str) {
        let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
            return;
        };
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = [self.size.x as usize, self.size.y as usize];
        let mut canvas = Canvas::new(size, crate::theme::palette_of(false).surface);
        canvas.draw(&self.ctx.tessellate(self.last.clone(), 1.0), &self.textures);
        let name = format!("{name}-{}x{}.png", size[0], size[1]);
        canvas.save(&std::path::Path::new(&dir).join(name));
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(Vec::new());
        }
    }

    /// Every painted text and where its centre is, when it is not clipped away.
    fn texts(&self) -> Vec<(String, Rect)> {
        fn walk(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
            match shape {
                egui::Shape::Text(t) => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    if clip.contains(rect.center()) {
                        out.push((t.galley.text().to_owned(), rect));
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in &self.last {
            walk(&s.shape, s.clip_rect, &mut out);
        }
        out
    }

    fn find(&self, want: &str) -> Option<Rect> {
        self.texts()
            .into_iter()
            .find(|(t, _)| t == want || t.ends_with(&format!("  {want}")))
            .map(|(_, r)| r)
    }

    /// `want`'s centre, wholly inside the window.
    fn on_screen(&self, want: &str) -> Pos2 {
        let rect = self
            .find(want)
            .unwrap_or_else(|| panic!("{want:?} at {:?}: {:?}", self.size, self.texts()));
        let window = Rect::from_min_size(Pos2::ZERO, self.size);
        assert!(
            window.expand(1.0).contains_rect(rect),
            "{want:?} at {rect:?} leaves {window:?}"
        );
        rect.center()
    }

    /// A click, or with a finger a tap.
    fn press(&mut self, pos: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let touch = |phase| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        };
        let mut down = vec![Event::PointerMoved(pos), button(true)];
        let mut up = vec![button(false)];
        if self.touch {
            down.insert(0, touch(egui::TouchPhase::Start));
            up.insert(0, touch(egui::TouchPhase::End));
            up.push(Event::PointerGone);
        }
        self.frame(down);
        self.frame(up);
        self.frames(3);
    }

    fn open_menu_holding(&mut self, header: bool) {
        let dots: Vec<_> = self
            .texts()
            .into_iter()
            .filter(|(t, _)| t == icons::DOTS_THREE)
            .map(|(_, r)| r.center())
            .collect();
        let at = if header {
            *dots
                .iter()
                .find(|p| p.y < 70.0)
                .expect("the header's More button")
        } else {
            *dots
                .iter()
                .find(|p| p.y > self.size.y / 2.0)
                .expect("the toolbar's More button")
        };
        self.press(at);
    }
}

#[test]
fn nothing_is_clipped_at_any_size() {
    for size in SIZES {
        for touch in [false, true] {
            for group in [false, true] {
                let screen = Screen::new(size, touch, group);
                // Voice, send's place (the like button or plane) and the emoji button.
                for icon in [
                    icons::MICROPHONE,
                    icons::SMILEY,
                    icons::STICKER,
                    icons::DOTS_THREE,
                ] {
                    screen.on_screen(icon);
                }
                screen.on_screen("\u{1F44D}");
                let window = Rect::from_min_size(Pos2::ZERO, screen.size);
                let mut wrong = crate::painted_checks::cut_off(&screen.last, window, &[]);
                wrong.extend(crate::painted_checks::faint(&screen.last));
                assert!(wrong.is_empty(), "{size:?} {touch} {group}: {wrong:#?}");
                for (text, rect) in screen.texts() {
                    assert!(
                        rect.center().x >= 0.0 && rect.center().x <= size.0,
                        "{text:?} at {rect:?} in {size:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn search_is_reachable_from_every_header() {
    for size in SIZES {
        for touch in [false, true] {
            let mut screen = Screen::new(size, touch, true);
            let header_search = screen
                .texts()
                .into_iter()
                .find(|(t, r)| t == icons::MAGNIFYING_GLASS && r.center().y < 70.0);
            let at = if let Some((_, rect)) = header_search {
                rect.center()
            } else {
                screen.open_menu_holding(true);
                screen.on_screen(t("chat.search_hint"))
            };
            screen.press(at);
            assert!(
                screen.actions.contains(&ConversationAction::ToggleSearch),
                "{size:?} touch {touch}"
            );
            screen.view.toggle_search();
            screen.frames(3);
            screen.on_screen(icons::X);
            screen.on_screen(icons::CARET_DOWN);
        }
    }
}

#[test]
fn tools_that_do_not_fit_are_in_the_more_menu() {
    let mut screen = Screen::new((320.0, 568.0), true, false);
    assert!(screen.find(crate::composer::icons::BANK).is_none());
    screen.open_menu_holding(false);
    let at = screen.on_screen(t("attach.send_bank"));
    screen.press(at);
    assert!(screen.actions.iter().any(|a| matches!(
        a,
        ConversationAction::Composer(out) if matches!(
            **out,
            crate::composer::ComposerOutput::Action(crate::composer::ComposerAction::BankAccount)
        )
    )));
}

#[test]
fn quick_messages_open_from_the_more_menu_too() {
    let mut screen = Screen::new((320.0, 568.0), true, false);
    screen.open_menu_holding(false);
    let at = screen.on_screen(t("composer.quick_messages"));
    screen.press(at);
    screen.frames(3);
    screen.on_screen(t("composer.quick_manage"));
}

#[test]
fn the_emoji_panel_fits_the_window() {
    for size in SIZES {
        for touch in [false, true] {
            let mut screen = Screen::new(size, touch, false);
            let at = screen.on_screen(icons::SMILEY);
            screen.press(at);
            screen.frames(3);
            for tab in ["emoji.tab_sticker", "emoji.tab_emoji", "emoji.tab_gif"] {
                screen.on_screen(t(tab));
            }
            // The bottom bar of the emoji tab is on screen too.
            screen.on_screen("Z");
        }
    }
}

/// Pictures of the screen and its menus under a finger, for looking at them.
#[test]
fn snapshot_phone_conversation() {
    if std::env::var_os("ZALOR_SNAPSHOT_DIR").is_none() {
        return;
    }
    for size in SIZES {
        let mut screen = Screen::new(size, size.0 < 1000.0, true);
        screen.save("conv");
        for touch in [false, true] {
            let mut picker = Screen::new(size, touch, true);
            with_members(&mut picker);
            picker.focus_input();
            picker.type_text("@");
            picker.save(if touch {
                "conv-mention-touch"
            } else {
                "conv-mention-mouse"
            });
        }
        if let Some(at) = screen.find(icons::SMILEY) {
            screen.press(at.center());
            screen.frames(8);
            screen.save("conv-emoji");
        }
    }
    for size in [(320.0, 568.0), (360.0, 800.0), (800.0, 360.0)] {
        let mut screen = Screen::new(size, true, true);
        screen.open_menu_holding(false);
        screen.save("conv-more");
        let mut screen = Screen::new(size, true, true);
        if screen
            .texts()
            .iter()
            .any(|(t, r)| t == icons::DOTS_THREE && r.center().y < 70.0)
        {
            screen.open_menu_holding(true);
            screen.save("conv-header-more");
        }
        let mut screen = Screen::new(size, true, true);
        screen.view.toggle_search();
        screen.frames(4);
        screen.save("conv-search");
        let mut screen = Screen::new(size, true, false);
        screen.open_menu_holding(false);
        if let Some(at) = screen.find(t("composer.format_text")) {
            screen.press(at.center());
        } else {
            screen.press(Pos2::new(1.0, 1.0));
            let at = screen.on_screen(icons::TEXT_AA);
            screen.press(at);
        }
        screen.save("conv-format");
    }
}

/// A group whose members are known, so "@" has someone to offer.
fn with_members(screen: &mut Screen) {
    screen.state.apply(ClientEvent::GroupMembersLoaded {
        conv: screen.conv.clone(),
        members: zalor_model::GroupMembers {
            members: vec![UserId::new("me"), UserId::new("lan")],
            admins: vec![],
            owner: Some(UserId::new("me")),
        },
        profiles: vec![zalor_model::Profile {
            user_id: UserId::new("lan"),
            display_name: "Lan Anh".into(),
            avatar_url: None,
        }],
    });
    screen.frames(2);
}

impl Screen {
    fn focus_input(&mut self) {
        self.ctx
            .memory_mut(|m| m.request_focus(crate::composer::input_id()));
        self.frames(3);
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.frames(3);
    }

    fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
        self.frames(3);
    }

    /// The messages the composer asked to send, as plain text.
    fn sent(&self) -> Vec<String> {
        self.actions
            .iter()
            .filter_map(|a| match a {
                ConversationAction::Composer(out) => match &**out {
                    crate::composer::ComposerOutput::Send { text, .. } => Some(text.text.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }
}

#[test]
fn shift_enter_breaks_the_line_and_enter_sends_once() {
    for touch in [false, true] {
        let mut screen = Screen::new((360.0, 800.0), touch, false);
        screen.focus_input();
        screen.type_text("một");
        screen.key(egui::Key::Enter, egui::Modifiers::SHIFT);
        screen.type_text("hai");
        assert!(screen.sent().is_empty());
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(screen.sent(), ["một\nhai"]);
    }
}

#[test]
fn a_mention_is_picked_by_keyboard_and_by_touch() {
    for size in SIZES {
        for touch in [false, true] {
            for by_key in [false, true] {
                let mut screen = Screen::new(size, touch, true);
                with_members(&mut screen);
                screen.focus_input();
                screen.type_text("@Lan");
                // The last one painted: the picker, over the log's sender name.
                let at = screen
                    .texts()
                    .into_iter()
                    .rfind(|(t, _)| t == "Lan Anh")
                    .expect("the mention picker")
                    .1
                    .center();
                if by_key {
                    screen.key(egui::Key::Enter, egui::Modifiers::NONE);
                } else {
                    screen.press(at);
                }
                assert!(screen.sent().is_empty(), "picking does not send");
                screen.key(egui::Key::Enter, egui::Modifiers::NONE);
                let sent = screen.sent();
                assert_eq!(sent.len(), 1, "{size:?} touch {touch} key {by_key}");
                assert_eq!(sent[0].trim(), "@Lan Anh", "{size:?} {touch} {by_key}");
            }
        }
    }
}

#[test]
fn a_quick_message_from_more_goes_where_the_cursor_is() {
    let mut screen = Screen::new((320.0, 568.0), true, false);
    screen.state.apply(ClientEvent::QuickMessagesLoaded(vec![
        zalor_model::QuickMessage {
            id: 1,
            keyword: "hi".into(),
            text: "chào bạn".into(),
            media: false,
        },
    ]));
    screen.focus_input();
    screen.type_text("ab");
    screen.key(egui::Key::ArrowLeft, egui::Modifiers::NONE);
    screen.open_menu_holding(false);
    let at = screen.on_screen(t("composer.quick_messages"));
    screen.press(at);
    screen.frames(3);
    let item = screen.on_screen("/hi  chào bạn");
    screen.press(item);
    screen.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(screen.sent(), ["achào bạnb"]);
}

#[test]
fn the_format_bar_formats_the_selection() {
    for os in SYSTEMS {
        for size in SIZES {
            for touch in [false, true] {
                let mut screen = Screen::new(size, touch, false);
                screen.ctx.set_os(os);
                screen.focus_input();
                screen.type_text("đậm");
                screen.key(egui::Key::A, command(os));
                if screen.find(icons::TEXT_AA).is_none() {
                    screen.open_menu_holding(false);
                    let entry = screen.on_screen(t("composer.format_text"));
                    screen.press(entry);
                } else {
                    let button = screen.on_screen(icons::TEXT_AA);
                    screen.press(button);
                }
                let bold = screen.on_screen(crate::composer::icons::TEXT_B);
                screen.press(bold);
                assert_eq!(
                    screen.ctx.memory(egui::Memory::focused),
                    Some(crate::composer::input_id()),
                    "the input keeps typing: {size:?} touch {touch}"
                );
                screen.key(egui::Key::Enter, egui::Modifiers::NONE);
                let bolded = screen.actions.iter().any(|a| {
                matches!(a, ConversationAction::Composer(out) if matches!(
                    &**out,
                    crate::composer::ComposerOutput::Send { text, .. } if !text.styles.is_empty()
                ))
            });
                assert!(bolded, "{size:?} touch {touch}: {:?}", screen.actions);
            }
        }
    }
}

#[test]
fn the_size_menu_previews_each_size() {
    let mut screen = Screen::new((1280.0, 800.0), false, false);
    let button = screen.on_screen(icons::TEXT_AA);
    screen.press(button);
    let size = screen.on_screen(crate::composer::icons::TEXT_T);
    screen.press(size);
    screen.frames(3);
    let heights: Vec<f32> = ["xl", "l", "m", "s"]
        .into_iter()
        .map(|name| {
            let key = format!("composer.fmt_{name}");
            screen
                .find(crate::i18n::t_dyn(&key))
                .expect("a size")
                .height()
        })
        .collect();
    assert!(heights.windows(2).all(|w| w[0] > w[1]), "{heights:?}");
}

/// A stranger with a long name: the warning, its buttons and the input all stay on screen.
#[test]
fn the_stranger_warning_leaves_room_for_the_input() {
    for size in SIZES {
        for touch in [false, true] {
            let mut screen = Screen::new(size, touch, false);
            let mut stranger = screen.state.conversation(&screen.conv).unwrap().clone();
            stranger.stranger = true;
            screen
                .state
                .apply(ClientEvent::ConversationsLoaded(vec![stranger]));
            screen.frames(3);
            screen.save("conv-stranger");
            screen.on_screen(t("contacts.add_friend"));
            // Where there is height for them, every button shows whole without scrolling.
            if size.1 >= 800.0 {
                screen.on_screen(t("contacts.stranger_report"));
                screen.on_screen(t("contacts.stranger_block"));
            }
            screen.on_screen(icons::SMILEY);
        }
    }
}

/// Opening the bar, and its colour menu, take the focus: the selection they act on must stay.
#[test]
fn a_selection_outlives_the_buttons_that_format_it() {
    for os in SYSTEMS {
        for (size, touch) in [((320.0, 568.0), true), ((1280.0, 800.0), false)] {
            let mut screen = Screen::new(size, touch, false);
            screen.ctx.set_os(os);
            screen.focus_input();
            screen.type_text("abc");
            screen.key(egui::Key::A, command(os));
            if screen.find(icons::TEXT_AA).is_none() {
                screen.open_menu_holding(false);
                let entry = screen.on_screen(t("composer.format_text"));
                screen.press(entry);
            } else {
                let button = screen.on_screen(icons::TEXT_AA);
                screen.press(button);
            }
            let menu = screen.on_screen(crate::composer::icons::TEXT_T);
            screen.press(menu);
            let choice = screen.on_screen(t("composer.fmt_xl"));
            screen.press(choice);
            screen.key(egui::Key::Enter, egui::Modifiers::NONE);
            let styled = screen.actions.iter().any(|a| {
                matches!(a, ConversationAction::Composer(out) if matches!(
                    &**out,
                    crate::composer::ComposerOutput::Send { text, .. } if !text.styles.is_empty()
                ))
            });
            assert!(styled, "{size:?}: {:?}", screen.actions);
        }
    }
}

/// A quick message picked from "More" replaces what was selected.
#[test]
fn a_quick_message_from_more_replaces_the_selection() {
    for os in SYSTEMS {
        let mut screen = Screen::new((320.0, 568.0), true, false);
        screen.ctx.set_os(os);
        screen.state.apply(ClientEvent::QuickMessagesLoaded(vec![
            zalor_model::QuickMessage {
                id: 1,
                keyword: "hi".into(),
                text: "chào bạn".into(),
                media: false,
            },
        ]));
        screen.focus_input();
        screen.type_text("abc");
        screen.key(egui::Key::A, command(os));
        screen.open_menu_holding(false);
        let at = screen.on_screen(t("composer.quick_messages"));
        screen.press(at);
        screen.frames(3);
        let item = screen.on_screen("/hi  chào bạn");
        screen.press(item);
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(screen.sent(), ["chào bạn"]);
    }
}

/// A message of the chat, `n` seconds after the first of the screen's.
fn said(n: i64) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new((1_000 + n).to_string()),
        local_id: None,
        sender: UserId::new("lan"),
        ts: Timestamp(1_700_000_000_000 + n * 1_000),
        body: MessageBody::Text(format!("tin {n}")),
        reactions: zalor_model::Reactions::default(),
    }
}

fn loads(screen: &Screen) -> Vec<&zalor_model::HistoryTarget> {
    screen
        .actions
        .iter()
        .filter_map(|a| match a {
            ConversationAction::LoadHistoryAt(target) => Some(target),
            _ => None,
        })
        .collect()
}

#[test]
fn go_to_date_fits_every_size_and_asks_for_that_day() {
    for size in SIZES {
        for touch in [false, true] {
            let mut screen = Screen::new(size, touch, false);
            screen.view.toggle_search();
            screen.frames(3);
            screen.save("search-bar");
            let at = screen.on_screen(t("chat.date_go"));
            screen.press(at);
            screen.on_screen(t("chat.date_go"));
            screen.on_screen(t("chat.date_show"));
            screen.frame(vec![Event::Text("01/01/2020".into())]);
            screen.frames(3);
            screen.save("date-jump");
            // The day is before all that is loaded and more may be stored: it asks.
            screen.state.apply(ClientEvent::LocalHistoryLoaded {
                conv: screen.conv.clone(),
                messages: vec![said(0)],
                has_older: true,
            });
            let at = screen.on_screen(t("chat.date_show"));
            screen.press(at);
            assert!(
                matches!(
                    loads(&screen)[..],
                    [zalor_model::HistoryTarget::Since(_), ..]
                ),
                "{size:?} touch {touch}"
            );
        }
    }
}

#[test]
fn a_stored_match_and_an_old_pin_are_loaded_from_this_device() {
    let mut screen = Screen::new((360.0, 800.0), true, false);
    screen.view.toggle_search();
    screen.frames(3);
    screen.frame(vec![Event::Text("xa lắm".into())]);
    screen.frames(2);
    assert!(screen.actions.iter().any(
        |a| matches!(a, ConversationAction::SearchHistory { query, .. } if query == "xa lắm")
    ));
    let filter = zalor_model::search_filter::Filter::default();
    let conv = screen.conv.clone();
    let _ = screen
        .state
        .request_history_search(&conv, "xa lắm", &filter);
    screen.state.apply(ClientEvent::HistorySearched {
        conv: conv.clone(),
        query: "xa lắm".into(),
        filter,
        hits: vec![(MsgId::new("7"), Timestamp(1_000))],
    });
    screen.frames(2);
    let wanted = zalor_model::HistoryTarget::Message(MsgId::new("7"));
    assert!(loads(&screen).contains(&&wanted));

    screen.view.close_search();
    screen.actions.clear();
    screen
        .view
        .open_pin(&screen.state, &conv, &MsgId::new("8"), &mut Vec::new());
    screen.frames(2);
    let pinned = zalor_model::HistoryTarget::Message(MsgId::new("8"));
    assert!(loads(&screen).contains(&&pinned));
}

#[test]
fn a_hole_in_a_group_has_a_button_that_loads_it() {
    for size in SIZES {
        for touch in [false, true] {
            let mut screen = Screen::new(size, touch, true);
            let conv = screen.conv.clone();
            for n in [1, 2, 90] {
                screen.state.apply(ClientEvent::MessageReceived {
                    conv: conv.clone(),
                    message: said(n),
                });
            }
            screen.frames(3);
            assert!(screen.find(t("chat.history_gap")).is_none());
            screen.state.apply(ClientEvent::CloudPageLoaded {
                conv: conv.clone(),
                before: None,
                ids: vec![MsgId::new("1090"), MsgId::new("1091")],
                has_more: true,
                at: Timestamp(1_700_000_100_000),
            });
            screen.frames(4);
            screen.save("gap");
            let at = screen.on_screen(t("chat.history_gap"));
            screen.press(at);
            assert!(
                screen.actions.iter().any(|a| matches!(
                    a,
                    ConversationAction::Log(crate::message_log::LogAction::LoadGap(_))
                )),
                "{size:?} touch {touch}"
            );
        }
    }
}
