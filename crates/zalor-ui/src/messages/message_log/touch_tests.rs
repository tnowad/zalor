//! The message list driven by a finger: the events `egui-winit` (Android, desktop touch) and
//! eframe's web backend make of a touch, which emulate a mouse next to `Event::Touch`.

use egui::{Event, Pos2, Rect, TouchPhase, vec2};
use zalor_model::{
    Account, ClientEvent, ConvId, ConversationKind, IncomingMessage, MessageBody, MsgId, State,
    Timestamp, UserId,
};

use super::{LogAction, MessageLog};
use crate::{msg_select, theme};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Platform {
    /// `egui_winit::State::on_touch`: the touch, then the emulated mouse.
    Winit,
    /// `eframe/src/web/events.rs`: the button first and no move on `touchstart`.
    Web,
}

const PLATFORMS: [Platform; 2] = [Platform::Winit, Platform::Web];

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn touch(phase: TouchPhase, pos: Pos2) -> Event {
    Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    }
}

impl Platform {
    fn down(self, p: Pos2) -> Vec<Event> {
        let start = touch(TouchPhase::Start, p);
        match self {
            Self::Winit => vec![start, Event::PointerMoved(p), button(p, true)],
            Self::Web => vec![button(p, true), start],
        }
    }

    fn moved(self, p: Pos2) -> Vec<Event> {
        let moved = touch(TouchPhase::Move, p);
        match self {
            Self::Winit => vec![moved, Event::PointerMoved(p)],
            Self::Web => vec![Event::PointerMoved(p), moved],
        }
    }

    fn up(self, p: Pos2) -> Vec<Event> {
        let end = touch(TouchPhase::End, p);
        match self {
            Self::Winit => vec![end, button(p, false), Event::PointerGone],
            Self::Web => vec![button(p, false), Event::PointerGone, end],
        }
    }
}

struct Rig {
    ctx: egui::Context,
    size: egui::Vec2,
    log: MessageLog,
    state: State,
    platform: Platform,
    actions: Vec<LogAction>,
    commands: Vec<egui::output::OutputCommand>,
    shapes: Vec<egui::epaint::ClippedShape>,
}

fn state_of(bodies: Vec<MessageBody>) -> State {
    state_from("lan", bodies)
}

/// A group chat of `bodies`, all from `sender` ("me" is the account).
fn state_from(sender: &str, bodies: Vec<MessageBody>) -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state.apply(ClientEvent::E2eeListed {
        peers: true,
        groups: true,
    });
    let conv = ConvId::new("a");
    state.apply(ClientEvent::ConversationsLoaded(vec![
        zalor_model::Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "a",
        ),
    ]));
    state.apply(ClientEvent::HistoryLoaded {
        conv,
        messages: (0_i64..)
            .zip(bodies)
            .map(|(i, body)| IncomingMessage {
                server_id: MsgId::new(format!("m{i}")),
                local_id: None,
                sender: UserId::new(sender),
                ts: Timestamp(1_700_000_000_000 + i * 60_000),
                body,
                reactions: zalor_model::Reactions::default(),
            })
            .collect(),
        has_older: false,
    });
    state
}

fn text(s: &str) -> MessageBody {
    MessageBody::Text(s.into())
}

fn long_chat() -> State {
    let line = |i| {
        format!(
            "line number {i} {}",
            "and more words to wrap ".repeat(usize::try_from(i % 7).unwrap())
        )
    };
    state_of((0..80).map(|i| text(&line(i))).collect())
}

fn one(s: &str) -> State {
    state_of(vec![text(s)])
}

impl Rig {
    fn new(platform: Platform, state: State) -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut rig = Self {
            ctx,
            size: vec2(400.0, 700.0),
            log: MessageLog::default(),
            state,
            platform,
            actions: Vec::new(),
            commands: Vec::new(),
            shapes: Vec::new(),
        };
        rig.idle(4);
        // Rows are measured under a time budget: on a busy machine four frames may not do it,
        // and a later height would move the offsets the tests compare.
        while rig.log.rows.as_ref().is_some_and(|r| !r.all_measured()) {
            rig.idle(1);
        }
        rig
    }

    fn frame(&mut self, events: Vec<Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(raw, |ui| {
            self.actions
                .extend(self.log.show(ui, &self.state, &ConvId::new("a")));
        });
        out.textures_delta.clear();
        self.commands.extend(out.platform_output.commands);
        self.shapes = out.shapes;
    }

    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(Vec::new());
        }
    }

    /// Where the middle of the first painted text containing `want` is.
    fn find(&self, want: &str) -> Option<Pos2> {
        fn walk(shape: &egui::Shape, want: &str) -> Option<Rect> {
            match shape {
                egui::Shape::Text(t) if t.galley.text().contains(want) => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| walk(s, want)),
                _ => None,
            }
        }
        self.shapes
            .iter()
            .find_map(|s| walk(&s.shape, want).filter(|r| s.clip_rect.intersects(*r)))
            .map(|r| r.center())
    }

    /// The left edge of the first painted text containing `want`.
    fn at_left(&self, want: &str) -> f32 {
        fn walk(shape: &egui::Shape, want: &str) -> Option<f32> {
            match shape {
                egui::Shape::Text(t) if t.galley.text().contains(want) => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()).min.x)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| walk(s, want)),
                _ => None,
            }
        }
        self.shapes
            .iter()
            .find_map(|s| walk(&s.shape, want))
            .unwrap_or_else(|| panic!("{want:?} is not painted"))
    }

    fn at(&self, want: &str) -> Pos2 {
        self.find(want)
            .unwrap_or_else(|| panic!("{want:?} is not painted"))
    }

    fn tap(&mut self, p: Pos2) {
        self.frame(self.platform.down(p));
        self.idle(2);
        self.frame(self.platform.up(p));
        self.idle(3);
    }

    fn long_press(&mut self, p: Pos2) {
        self.frame(self.platform.down(p));
        self.idle(60);
        self.frame(self.platform.up(p));
        self.idle(3);
    }

    /// A finger going from `from` by `delta` in `steps` frames, then lifted.
    fn swipe(&mut self, from: Pos2, delta: egui::Vec2, steps: u16) {
        self.frame(self.platform.down(from));
        let mut p = from;
        for i in 1..=steps {
            p = from + delta * (f32::from(i) / f32::from(steps));
            self.frame(self.platform.moved(p));
        }
        self.frame(self.platform.up(p));
    }

    fn opened(&self, url: &str) -> bool {
        self.commands
            .iter()
            .any(|c| matches!(c, egui::output::OutputCommand::OpenUrl(u) if u.url == url))
    }

    fn copied(&self) -> Option<&str> {
        self.commands.iter().find_map(|c| match c {
            egui::output::OutputCommand::CopyText(t) => Some(t.as_str()),
            _ => None,
        })
    }

    fn reacted(&self) -> bool {
        self.actions
            .iter()
            .any(|a| matches!(a, LogAction::React { .. }))
    }

    /// The centres of the react buttons painted, top to bottom.
    fn react_buttons(&self) -> Vec<Pos2> {
        let fill = theme::palette_of(self.ctx.theme() == egui::Theme::Dark).reaction_bg;
        let mut out: Vec<Pos2> = self
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Circle(c) if c.fill == fill => Some(c.center),
                _ => None,
            })
            .collect();
        out.sort_by(|a, b| a.y.total_cmp(&b.y));
        out.dedup();
        out
    }
}

/// Every visible row's number and height on screen.
fn rows(rig: &Rig) -> Vec<(u32, f32)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(u32, f32)>) {
        match shape {
            egui::Shape::Text(t) => {
                let text = t.galley.text();
                let number = text
                    .strip_prefix("line number ")
                    .or_else(|| text.strip_prefix("https://example.com/"))
                    .and_then(|s| s.split(' ').next()?.parse().ok());
                if let Some(n) = number {
                    out.push((n, t.pos.y));
                }
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    rig.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

/// How far down the screen the rows seen both times moved.
fn moved(before: &[(u32, f32)], after: &[(u32, f32)]) -> f32 {
    before
        .iter()
        .find_map(|(n, y)| after.iter().find(|(m, _)| m == n).map(|(_, to)| to - y))
        .expect("a row stays on screen")
}

/// A vertical swipe starting at `from` scrolls towards older messages, following the finger,
/// and coasts on.
fn assert_scrolls(rig: &mut Rig, from: Pos2, what: &str) {
    rig.frame(rig.platform.down(from));
    let mut p = from;
    let mut followed = 0.0;
    for _ in 0..6 {
        let before = rows(rig);
        p.y += 25.0;
        rig.frame(rig.platform.moved(p));
        let step = moved(&before, &rows(rig));
        followed += step;
    }
    assert!(
        followed > 100.0,
        "{what}: the rows follow the finger ({followed})"
    );
    rig.frame(rig.platform.up(p));
    let mut coasted = 0.0;
    for _ in 0..10 {
        let before = rows(rig);
        rig.idle(1);
        let step = moved(&before, &rows(rig));
        coasted += step;
    }
    assert!(
        coasted > 20.0,
        "{what}: it keeps going after the finger lifts ({coasted})"
    );
    assert_eq!(msg_select::selected_text(&rig.ctx), None, "{what}");
}

#[test]
fn a_swipe_starting_on_a_text_bubble_scrolls() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, long_chat());
        rig.tap(Pos2::new(350.0, 100.0));
        let on_text = rig.at("line number 75");
        assert_scrolls(&mut rig, on_text, &format!("{platform:?}"));
    }
}

#[test]
fn a_swipe_starting_beside_a_bubble_scrolls() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, long_chat());
        rig.tap(Pos2::new(350.0, 100.0));
        let beside = Pos2::new(350.0, rig.at("line number 75").y);
        assert_scrolls(&mut rig, beside, &format!("{platform:?}"));
    }
}

#[test]
fn a_swipe_starting_on_a_link_scrolls_and_does_not_open_it() {
    for platform in PLATFORMS {
        let links = (0..40).map(|i| text(&format!("https://example.com/{i}")));
        let mut rig = Rig::new(platform, state_of(links.collect()));
        rig.tap(Pos2::new(350.0, 100.0));
        let p = rig.at("https://example.com/36");
        assert_scrolls(&mut rig, p, &format!("{platform:?}"));
        assert!(rig.commands.is_empty(), "{platform:?}");
    }
}

#[test]
fn a_long_press_offers_reply_and_select_text() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, one("hello there"));
        let p = rig.at("hello there");
        rig.long_press(p);
        assert!(rig.find("Reply").is_some(), "{platform:?}");
        assert!(rig.find("Select text").is_some(), "{platform:?}");
        let reply = rig.at("Reply");
        rig.tap(reply);
        assert!(
            rig.actions.iter().any(|a| matches!(a, LogAction::Reply(_))),
            "{platform:?}"
        );
    }
}

/// The palette at the top of the long-press menu reacts.
#[test]
fn a_long_press_then_a_tap_on_an_icon_reacts() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, one("hello there"));
        let p = rig.at("hello there");
        rig.long_press(p);
        // The palette row is above "Pin": its second icon.
        let pin = rig.at("Pin");
        rig.tap(Pos2::new(pin.x + 3.5, pin.y - 39.0));
        assert!(rig.reacted(), "{platform:?}");
    }
}

#[test]
fn a_tap_on_a_link_opens_it() {
    for platform in PLATFORMS {
        let url = "https://example.com/a/rather/long/path";
        let mut rig = Rig::new(platform, one(url));
        let p = rig.at(url);
        rig.tap(p);
        assert!(rig.opened(url), "{platform:?}");
    }
}

#[test]
fn a_tap_reaches_the_react_button() {
    for platform in PLATFORMS {
        // Two messages: the older one has no react button until it is tapped.
        let mut rig = Rig::new(platform, state_of(vec![text("first one"), text("second")]));
        let below = |rig: &Rig| {
            let top = rig.at("first one").y;
            let mut buttons = rig.react_buttons();
            buttons.retain(|p| p.y > top);
            buttons
        };
        let buttons = below(&rig);
        assert_eq!(buttons.len(), 1, "the newest message always has one");
        rig.tap(buttons[0]);
        assert!(rig.reacted(), "{platform:?}: the newest's button reacts");
        rig.actions.clear();
        let older = rig.at("first one");
        rig.tap(older);
        let buttons = below(&rig);
        assert_eq!(buttons.len(), 2, "{platform:?}: a tap on a bubble shows it");
        rig.tap(buttons[0]);
        assert!(rig.reacted(), "{platform:?}: and a tap on it reacts");
    }
}

/// Compact bubbles keep no room for the react button: what a tap on the next message hits is that
/// message, not a target of the one above that is not seen.
#[test]
fn a_tap_on_the_next_message_does_not_react_to_the_one_above() {
    for platform in PLATFORMS {
        let next = "the second, a good deal longer than the first";
        let mut rig = Rig::new(platform, state_of(vec![text("first one"), text(next)]));
        let first = rig.at("first one");
        rig.tap(first);
        let top = first.y;
        let button = rig
            .react_buttons()
            .into_iter()
            .find(|p| p.y > top)
            .expect("the tapped bubble's button");
        rig.actions.clear();
        rig.tap(Pos2::new(button.x, rig.at(next).y));
        assert!(!rig.reacted(), "{platform:?}");
    }
}

/// "Show more" stands right under the folded text: its target must not take the last line's taps.
#[test]
fn a_tap_on_a_link_in_the_last_shown_line_opens_it() {
    for platform in PLATFORMS {
        let mut lines: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        lines[14] = "https://a.vn/last".into();
        let mut rig = Rig::new(platform, one(&lines.join("\n")));
        let middle = rig.at("line 0");
        let more = rig.at("Show more");
        let left = rig.at_left("line 0");
        // A first touch, beside the bubble, so that the targets are a finger's.
        rig.tap(Pos2::new(390.0, 300.0));
        // The galley is 15 lines; a tap low on its last one.
        let line = 22.0;
        rig.tap(Pos2::new(left + 30.0, middle.y + 7.5 * line - 4.0));
        assert!(rig.opened("https://a.vn/last"), "{platform:?}");
        rig.tap(more);
        assert!(rig.find("line 29").is_some(), "{platform:?}: unfolded");
    }
}

#[test]
fn a_double_tap_replies_beside_and_selects_a_word() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, one("hello there"));
        let p = rig.at("hello there");
        let beside = Pos2::new(350.0, p.y);
        for _ in 0..2 {
            rig.frame(platform.down(beside));
            rig.frame(platform.up(beside));
        }
        assert!(
            rig.actions.iter().any(|a| matches!(a, LogAction::Reply(_))),
            "{platform:?}"
        );
        rig.idle(60);
        for _ in 0..2 {
            rig.frame(platform.down(p));
            rig.frame(platform.up(p));
        }
        assert!(
            msg_select::selected_text(&rig.ctx).is_some(),
            "{platform:?}"
        );
    }
}

/// The message menu's "Select text" on the bubble with `want`.
fn choose_select_text(rig: &mut Rig, want: &str) {
    let p = rig.at(want);
    rig.long_press(p);
    let entry = rig.at("Select text");
    rig.tap(entry);
}

#[test]
fn select_text_mode_drags_a_selection_copies_it_and_has_a_way_out() {
    for platform in PLATFORMS {
        let lines = (0..40).map(|i| text(&format!("line number {i} of the chat")));
        let mut rig = Rig::new(platform, state_of(lines.collect()));
        choose_select_text(&mut rig, "line number 36");
        assert!(rig.find("Done").is_some(), "{platform:?}");
        let offset = rig.log.frame.offset;
        let p = rig.at("line number 36");
        rig.swipe(p - vec2(50.0, 0.0), vec2(90.0, 0.0), 6);
        rig.idle(3);
        let selected = msg_select::selected_text(&rig.ctx)
            .unwrap_or_else(|| panic!("{platform:?}: a drag selects"));
        assert!(
            "line number 36 of the chat".contains(&selected),
            "{selected}"
        );
        assert!(
            (rig.log.frame.offset - offset).abs() < 0.5,
            "{platform:?} {offset} {}",
            rig.log.frame.offset
        );
        // Copy takes the selection and leaves.
        let copy = rig.at("Copy");
        rig.commands.clear();
        rig.tap(copy);
        assert_eq!(rig.copied(), Some(selected.as_str()), "{platform:?}");
        assert!(rig.find("Done").is_none(), "{platform:?}");

        // Another bubble still scrolls while the mode is on.
        choose_select_text(&mut rig, "line number 36");
        let other = rig.at("line number 33");
        rig.swipe(other, vec2(0.0, 40.0), 6);
        rig.idle(60);
        assert!(offset - rig.log.frame.offset > 30.0, "{platform:?}");
        // Done leaves, and the bubble scrolls again.
        let done = rig.at("Done");
        rig.tap(done);
        assert!(rig.find("Done").is_none(), "{platform:?}");
        let p = rig.at("line number 33");
        assert_scrolls(&mut rig, p, &format!("{platform:?} after Done"));
    }
}

/// A mouse, also after a finger was used, drags a selection and gets no touch extras.
#[test]
fn a_mouse_still_selects_by_dragging() {
    for after_touch in [false, true] {
        let mut rig = Rig::new(Platform::Winit, one("hello there my friend"));
        if after_touch {
            rig.tap(Pos2::new(350.0, 100.0));
        }
        let p = rig.at("hello there");
        rig.frame(vec![Event::PointerMoved(p - vec2(40.0, 0.0))]);
        rig.frame(vec![button(p - vec2(40.0, 0.0), true)]);
        rig.frame(vec![Event::PointerMoved(p)]);
        rig.frame(vec![Event::PointerMoved(p + vec2(40.0, 0.0))]);
        rig.frame(vec![button(p + vec2(40.0, 0.0), false)]);
        assert!(
            msg_select::selected_text(&rig.ctx).is_some(),
            "after_touch={after_touch}"
        );
        // Right-click: no "Select text".
        for pressed in [true, false] {
            rig.frame(vec![Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        rig.idle(2);
        assert!(rig.find("Pin").is_some());
        assert!(
            rig.find("Select text").is_none(),
            "after_touch={after_touch}"
        );
    }
}

/// No tap first: egui has seen no touch screen yet.
#[test]
fn the_first_touch_of_a_session_scrolls() {
    for platform in PLATFORMS {
        for x in [None, Some(350.0)] {
            let mut rig = Rig::new(platform, long_chat());
            let mut p = rig.at("line number 75");
            p.x = x.unwrap_or(p.x);
            assert_scrolls(&mut rig, p, &format!("{platform:?} {x:?}"));
        }
    }
}

#[test]
fn a_finger_scrolls_right_after_the_mouse_was_used() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, long_chat());
        // A touch screen already seen, then the mouse again.
        rig.tap(Pos2::new(350.0, 100.0));
        let p = rig.at("line number 75");
        rig.frame(vec![Event::PointerMoved(p)]);
        rig.idle(3);
        assert_scrolls(&mut rig, p, &format!("{platform:?}"));
    }
}

#[test]
fn a_message_arriving_under_a_resting_finger_is_scrolled_to_on_the_lift() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, long_chat());
        rig.tap(Pos2::new(350.0, 100.0));
        rig.idle(3);
        let p = rig.at("line number 75");
        rig.frame(platform.down(p));
        rig.idle(2);
        let before = rows(&rig);
        rig.state.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("a"),
            message: IncomingMessage {
                server_id: MsgId::new("late"),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1_700_100_000_000),
                body: text("just arrived"),
                reactions: zalor_model::Reactions::default(),
            },
        });
        rig.idle(3);
        assert!(moved(&before, &rows(&rig)).abs() < 0.5, "{platform:?}");
        rig.frame(platform.up(p));
        rig.idle(5);
        assert!(rig.find("just arrived").is_some(), "{platform:?}");
    }
}

#[test]
fn select_text_ends_when_its_message_is_deleted() {
    let mut rig = Rig::new(
        Platform::Winit,
        state_of(vec![text("first"), text("second")]),
    );
    choose_select_text(&mut rig, "first");
    assert!(rig.find("Done").is_some());
    rig.state.apply(ClientEvent::MessageDeleted {
        conv: ConvId::new("a"),
        msg: MsgId::new("m0"),
    });
    rig.idle(3);
    assert!(rig.find("Done").is_none());
    assert_eq!(msg_select::text_mode(&rig.ctx), None);
}

// ---- swipe to reply -------------------------------------------------------------------------

impl Rig {
    fn replied(&self) -> bool {
        self.actions
            .iter()
            .any(|a| matches!(a, LogAction::Reply(_)))
    }
}

#[test]
fn a_swipe_towards_the_middle_replies() {
    for platform in PLATFORMS {
        for (sender, way) in [("lan", 1.0), ("me", -1.0)] {
            let mut rig = Rig::new(platform, state_from(sender, vec![text("hello there")]));
            let from = rig.at("hello there");
            rig.frame(rig.platform.down(from));
            let mut p = from;
            for _ in 0..6 {
                p.x += way * 15.0;
                rig.frame(rig.platform.moved(p));
            }
            let pulled = rig.at("hello there").x - from.x;
            assert!(
                pulled * way > 40.0,
                "{platform:?} {sender}: it follows ({pulled})"
            );
            rig.frame(rig.platform.up(p));
            rig.idle(2);
            assert!(rig.replied(), "{platform:?} {sender}");
            assert!(
                (rig.at("hello there").x - from.x).abs() < 0.5,
                "back in place"
            );
            // The other way is not a reply.
            rig.actions.clear();
            rig.swipe(from, vec2(-way * 90.0, 0.0), 6);
            assert!(!rig.replied(), "{platform:?} {sender}");
        }
    }
}

#[test]
fn a_short_slow_swipe_or_a_scroll_does_not_reply() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, long_chat());
        rig.tap(Pos2::new(350.0, 100.0));
        let from = rig.at("line number 75");
        rig.swipe(from, vec2(40.0, 0.0), 40);
        rig.idle(3);
        rig.swipe(from, vec2(60.0, 120.0), 8);
        rig.idle(3);
        assert!(!rig.replied(), "{platform:?}");
        // A sideways swipe leaves the log where it is.
        let from = Pos2::new(120.0, 300.0);
        rig.idle(60);
        let before = rows(&rig);
        rig.swipe(from, vec2(100.0, 20.0), 8);
        rig.idle(3);
        assert!(rig.replied(), "{platform:?}");
        assert!(moved(&before, &rows(&rig)).abs() < 8.0, "{platform:?}");
    }
}

#[test]
fn a_swipe_from_the_screen_edge_or_in_select_text_does_nothing() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, one("hello there"));
        let at = rig.at("hello there");
        rig.swipe(Pos2::new(12.0, at.y), vec2(120.0, 0.0), 6);
        rig.idle(3);
        assert!(!rig.replied(), "{platform:?}: the edge is Back's");
        msg_select::begin_text(&rig.ctx, "a", rig.log.rows.as_ref().unwrap().uids[0]);
        rig.idle(2);
        rig.swipe(at, vec2(100.0, 0.0), 6);
        rig.idle(3);
        assert!(!rig.replied(), "{platform:?}: the drag selects");
    }
}

#[test]
fn a_pinch_or_a_cancelled_touch_does_not_reply() {
    let mut rig = Rig::new(Platform::Winit, one("hello there"));
    let from = rig.at("hello there");
    let to = from + vec2(100.0, 0.0);
    let second = |phase| Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(2),
        phase,
        pos: Pos2::new(300.0, 100.0),
        force: None,
    };
    rig.frame(rig.platform.down(from));
    rig.frame(vec![second(TouchPhase::Start)]);
    rig.frame(rig.platform.moved(to));
    rig.frame(vec![second(TouchPhase::End)]);
    rig.frame(rig.platform.up(to));
    rig.idle(3);
    assert!(!rig.replied(), "a pinch");
    rig.frame(rig.platform.down(from));
    rig.frame(rig.platform.moved(to));
    rig.frame(vec![touch(TouchPhase::Cancel, to), Event::PointerGone]);
    rig.idle(3);
    assert!(!rig.replied(), "cancelled");
    // And the next swipe works.
    rig.swipe(from, vec2(100.0, 0.0), 6);
    rig.idle(3);
    assert!(rig.replied());
}

#[test]
fn closing_the_conversation_ends_select_text() {
    let mut rig = Rig::new(Platform::Winit, one("hello there"));
    let uid = rig.log.rows.as_ref().unwrap().uids[0];
    msg_select::begin_text(&rig.ctx, "a", uid);
    rig.idle(2);
    assert!(msg_select::text_mode(&rig.ctx).is_some());
    // Back to the chat list for a frame, then the same conversation again.
    let mut out = rig.ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    rig.idle(1);
    assert_eq!(msg_select::text_mode(&rig.ctx), None);
}

/// The targets under a bubble are 44 pt under a finger and do not overlap each other.
#[test]
fn reaction_targets_are_apart_for_a_finger() {
    let mut state = one("hello there");
    let conv = ConvId::new("a");
    state.apply(ClientEvent::ReactionChanged {
        conv: conv.clone(),
        msg: MsgId::new("m0"),
        user: UserId::new("lan"),
        emoji: Some("👍".into()),
        action: None,
    });
    let mut rig = Rig::new(Platform::Winit, state);
    rig.tap(Pos2::new(350.0, 100.0));
    let bubble = Rect::from_min_size(Pos2::new(66.0, 100.0), vec2(120.0, 60.0));
    let react = super::hover::react_target(&rig.ctx, bubble, true);
    assert!(react.width() >= 44.0 && react.height() >= 44.0);
    assert!(react.min.y >= bubble.max.y - 13.0);
    assert!(
        react.max.y
            <= bubble.max.y
                + super::metrics::touch_react_space(crate::look::Density::default().pad().y)
    );
}

/// A voice message and, if `reacted`, an own newest message with a reaction.
fn voice_state() -> State {
    state_of(vec![MessageBody::Attachment(zalor_model::Attachment {
        kind: zalor_model::AttachmentKind::Voice,
        name: "a.aac".into(),
        url: Some("https://example.com/a.aac".into()),
        duration_ms: 12_000,
        ..zalor_model::Attachment::default()
    })])
}

/// The card is too low for two 44 pt buttons: "to text" must get the tap, not the save button.
#[test]
fn a_tap_on_to_text_converts_and_does_not_save() {
    for platform in PLATFORMS {
        let mut rig = Rig::new(platform, voice_state());
        rig.tap(Pos2::new(350.0, 100.0));
        rig.idle(3);
        let button = rig.at(crate::icons::TEXT_AA);
        for offset in [vec2(0.0, 0.0), vec2(-18.0, 18.0), vec2(18.0, -18.0)] {
            rig.actions.clear();
            rig.tap(button + offset);
            assert!(
                matches!(rig.actions.as_slice(), [LogAction::VoiceToText(_)]),
                "{platform:?} {offset:?}: {:?}",
                rig.actions
            );
        }
        assert!(rig.find(crate::icons::DOWNLOAD_SIMPLE).is_none());
    }
}

/// A voice message of an encrypted chat, or of one not known to be plain, has no "to text"
/// (the recording would go to Zalo AI), by button or by the setting; saving stays.
#[test]
fn an_encrypted_or_unknown_chat_offers_no_to_text() {
    for platform in PLATFORMS {
        let mut state = voice_state();
        state.apply(ClientEvent::E2eeListed {
            peers: false,
            groups: false,
        });
        let mut rig = Rig::new(platform, state);
        rig.tap(Pos2::new(350.0, 100.0));
        rig.idle(3);
        assert!(rig.find(crate::icons::TEXT_AA).is_none(), "{platform:?}");
        assert!(
            !rig.actions
                .iter()
                .any(|a| matches!(a, LogAction::VoiceToText(_)))
        );
    }
}

/// Rows with buttons inside the bubble are measured apart for a finger, and no taller than
/// they estimate by much.
#[test]
fn template_card_buttons_are_a_target_tall_for_a_finger() {
    for platform in PLATFORMS {
        let state = state_of(vec![MessageBody::Template(Box::new(
            zalor_model::Template {
                buttons: vec![zalor_model::TemplateButton {
                    label: "Open".into(),
                    url: Some("https://example.com/open".into()),
                    action: None,
                }],
                ..zalor_model::Template::default()
            },
        ))]);
        let mut rig = Rig::new(platform, state);
        let height = |rig: &Rig| rig.log.rows.as_ref().map_or(0.0, |r| r.heights[0]);
        let mouse = height(&rig);
        rig.tap(Pos2::new(350.0, 100.0));
        rig.idle(3);
        assert!(height(&rig) >= mouse + 11.0, "{mouse} {}", height(&rig));
        let button = rig.at("Open");
        rig.tap(button);
        assert!(rig.opened("https://example.com/open"));
    }
}

#[test]
fn a_tap_on_a_link_card_opens_it() {
    for platform in PLATFORMS {
        let url = "https://example.com/card";
        let card = MessageBody::Link(zalor_model::LinkPreview {
            url: url.into(),
            title: "A page".into(),
            description: String::new(),
            thumb_url: None,
            site: String::new(),
            sticker_pack: None,
            text: String::new(),
        });
        let mut rig = Rig::new(platform, state_of(vec![card]));
        let p = rig.at("A page");
        rig.tap(p);
        assert!(rig.opened(url), "{platform:?}");
    }
}

/// The pill of the newest own message clears the react button, with and without reactions.
#[test]
fn the_status_pill_is_under_the_react_button() {
    for (touch, reacted) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut state = state_from("me", vec![text("hello there")]);
        if reacted {
            state.apply(ClientEvent::ReactionChanged {
                conv: ConvId::new("a"),
                msg: MsgId::new("m0"),
                user: UserId::new("lan"),
                emoji: Some("👍".into()),
                action: None,
            });
        }
        let mut rig = Rig::new(Platform::Winit, state);
        if touch {
            rig.tap(Pos2::new(350.0, 100.0));
            let bubble = rig.at("hello there");
            if rig.react_buttons().is_empty() {
                rig.tap(bubble);
            }
            rig.idle(3);
        } else {
            let bubble = rig.at("hello there");
            rig.frame(vec![Event::PointerMoved(bubble)]);
            rig.idle(3);
        }
        let buttons = rig.react_buttons();
        // Under the pointer the reply and "more" buttons are round too: the react button is
        // the lowest one.
        let react = buttons.last().expect("a react button");
        let pill = rig.at(crate::i18n::t("receipt.sent"));
        let below = pill.y - super::metrics::STATUS_HEIGHT / 2.0 - react.y;
        assert!(
            below >= super::metrics::REACT_SIZE / 2.0,
            "touch={touch} reacted={reacted}: {below}"
        );
    }
}

/// A long group name in the intro wraps inside a narrow log, above the avatars, and leaves the
/// rows under it where they were.
#[test]
fn a_long_group_name_fits_the_intro() {
    let name = "Hội đồng hương Thừa Thiên Huế tại Thành phố Hồ Chí Minh khóa hai nghìn hai mươi";
    for width in [320.0, 360.0] {
        let mut tops = Vec::new();
        for name in ["Huế", name] {
            let mut state = one("hello there");
            let mut conv = state.conversation(&ConvId::new("a")).unwrap().clone();
            conv.name = name.into();
            state.apply(ClientEvent::ConversationsLoaded(vec![conv]));
            let mut rig = Rig::new(Platform::Winit, state);
            rig.size = vec2(width, 568.0);
            rig.idle(4);
            let painted = rig
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == name => Some(t.clone()),
                    _ => None,
                })
                .expect("the name");
            let rect = painted.galley.rect.translate(painted.pos.to_vec2());
            assert!(
                rect.min.x >= 0.0 && rect.max.x <= width,
                "{width}: {rect:?}"
            );
            assert!(painted.galley.rows.len() <= 2);
            let header = rig.log.rows.as_ref().unwrap().header;
            assert!((header - super::metrics::INTRO_HEIGHT).abs() < f32::EPSILON);
            let avatars = super::metrics::INTRO_FIRST_ROW - super::metrics::INTRO_AVATAR / 2.0;
            assert!(rect.height() <= avatars, "{width}: {rect:?}");
            tops.push(rig.at("hello there").y);
        }
        assert!((tops[0] - tops[1]).abs() < 0.5, "{width}: {tops:?}");
    }
}

/// A poll's widget and the card under its notice have taller buttons for a finger: their rows
/// are measured again, not taken from the mouse's heights.
#[test]
fn poll_rows_are_measured_again_for_a_finger() {
    use zalor_model::group_tools::{Poll, PollOption, ToolEvent};
    for event in [None, Some("lan voted in the poll: Lunch?".to_owned())] {
        let mut state = one("hello there");
        state.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("a"),
            message: IncomingMessage {
                server_id: MsgId::new("p"),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1_700_000_100_000),
                body: MessageBody::Poll(zalor_model::Poll {
                    question: "Lunch?".into(),
                    event: event.clone(),
                    poll_id: Some(7),
                }),
                reactions: zalor_model::Reactions::default(),
            },
        });
        state.apply(ClientEvent::GroupTools(ToolEvent::Loaded {
            conv: ConvId::new("a"),
            polls: Some(vec![Poll {
                id: 7,
                conv: ConvId::new("a"),
                question: "Lunch?".into(),
                options: vec![PollOption {
                    id: 1,
                    content: "Noodles".into(),
                    ..PollOption::default()
                }],
                ..Poll::default()
            }]),
            reminders: None,
            notes: None,
        }));
        let mut rig = Rig::new(Platform::Winit, state);
        let height = |rig: &Rig| rig.log.rows.as_ref().map_or(0.0, |r| r.heights[1]);
        let mouse = height(&rig);
        rig.tap(Pos2::new(390.0, 100.0));
        rig.idle(3);
        assert!(
            height(&rig) >= mouse + 11.0,
            "{event:?}: {mouse} {}",
            height(&rig)
        );
    }
}

/// The newest own message is taller by the room for its react button once the server has it:
/// a log at the bottom stays there with the pill in view, the row's estimate agrees, and jumps
/// still land on their rows.
#[test]
fn the_newest_own_message_stays_in_view_when_the_server_takes_it() {
    for (platform, touch) in PLATFORMS.into_iter().flat_map(|p| [(p, false), (p, true)]) {
        let conv = ConvId::new("a");
        let mut rig = Rig::new(platform, long_chat());
        if touch {
            rig.tap(Pos2::new(390.0, 100.0));
            rig.idle(3);
        }
        let command = rig.state.send_text(
            &conv,
            "my last words",
            Timestamp(1_700_000_000_000 + 90 * 60_000),
        );
        let Some(zalor_model::Command::SendText { local_id, .. }) = command else {
            panic!("{command:?}");
        };
        rig.idle(4);
        let height = |rig: &Rig| {
            let rows = rig.log.rows.as_ref().expect("rows");
            *rows.heights.last().expect("a row")
        };
        let pending = height(&rig);
        rig.state.apply(ClientEvent::SendAcked {
            conv: conv.clone(),
            local_id,
            server_id: MsgId::new("mine"),
            ts: Timestamp(1_700_000_000_000 + 90 * 60_000),
        });
        rig.idle(4);
        let what = format!("{platform:?} touch={touch}");
        assert!(height(&rig) > pending, "{what}");
        let frame = &rig.log.frame;
        assert!(
            (frame.offset - frame.max_offset).abs() < 0.5,
            "{what}: {frame:?}"
        );
        let pill = rig.at(crate::i18n::t("receipt.sent"));
        assert!(
            pill.y + super::metrics::STATUS_HEIGHT / 2.0 <= rig.size.y,
            "{what}: {pill:?}"
        );
        let rows = rig.log.rows.as_ref().expect("rows");
        let newest = rig.state.messages(&conv).unwrap().last().unwrap();
        let spec = *rows.specs.last().expect("a row");
        assert!(
            !spec.touch,
            "{what}: no reactions, the same row in both modes"
        );
        let estimate = super::rows::estimate_height(newest, spec, rig.size.x);
        assert!(
            (estimate - height(&rig)).abs() <= 6.0,
            "{what}: {estimate} vs {}",
            height(&rig)
        );
        // A jump away and back to the newest message.
        let (first, last) = (rows.uids[10], newest.uid);
        rig.log.jump_to(first);
        rig.idle(4);
        assert!(rig.log.frame.painted.contains(&first), "{what}");
        rig.log.jump_to(last);
        rig.idle(4);
        let frame = &rig.log.frame;
        assert!(
            (frame.offset - frame.max_offset).abs() < 0.5,
            "{what}: {frame:?}"
        );
        assert!(rig.find("my last words").is_some(), "{what}");
    }
}

/// The jump buttons stand above the status pill of the newest own message, not on it.
#[test]
fn the_jump_button_keeps_off_the_status_pill() {
    for size in [vec2(386.0, 260.0), vec2(400.0, 700.0)] {
        let mut state = long_chat();
        let conv = ConvId::new("a");
        let mut chat = zalor_model::Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "a",
        );
        chat.unread = 60;
        state.apply(ClientEvent::ConversationsLoaded(vec![chat]));
        let _ = state.open_conversation(&conv);
        let _ = state.send_text(&conv, "mine", Timestamp(1_700_010_000_000));
        let mut rig = Rig::new(Platform::Winit, state);
        rig.size = size;
        rig.idle(30);
        let button = rig.at(crate::icons::CARET_DOUBLE_UP);
        let pill = rig.at(crate::i18n::t("receipt.sending"));
        let radius = crate::log_extras::SCROLL_BUTTON / 2.0;
        let above = pill.y - super::metrics::STATUS_HEIGHT / 2.0 - (button.y + radius);
        assert!(
            above >= 0.0,
            "{size:?}: button {button:?}, pill {pill:?}: {above}"
        );
    }
}

/// A short message without a time line: its reactions and the react button stay under the text.
#[test]
fn the_reactions_of_a_short_message_stay_off_its_text() {
    fn text_bottom(shape: &egui::Shape, want: &str) -> Option<f32> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => Some(t.pos.y + t.galley.rect.max.y),
            egui::Shape::Vec(v) => v.iter().find_map(|s| text_bottom(s, want)),
            _ => None,
        }
    }
    for density in [
        crate::look::Density::Compact,
        crate::look::Density::Comfortable,
    ] {
        for sender in ["lan", "me"] {
            for words in ["ok", "a message a good deal longer than the pills under it"] {
                let mut state = state_from(sender, vec![text(words), text("and the time")]);
                state.apply(ClientEvent::ReactionChanged {
                    conv: ConvId::new("a"),
                    msg: MsgId::new("m0"),
                    user: UserId::new("lan"),
                    emoji: Some("👍".into()),
                    action: None,
                });
                let mut rig = Rig::new(Platform::Winit, state);
                let look = crate::look::LookPrefs {
                    density,
                    ..Default::default()
                };
                crate::look::set(&rig.ctx, &look, &std::sync::Arc::default());
                rig.idle(6);
                let bottom = rig
                    .shapes
                    .iter()
                    .find_map(|s| text_bottom(&s.shape, words))
                    .expect("the message");
                // The one of this message: the nearest to its text.
                let react = rig
                    .react_buttons()
                    .into_iter()
                    .min_by(|a, b| (a.y - bottom).abs().total_cmp(&(b.y - bottom).abs()))
                    .expect("its react button");
                assert!(
                    react.y - super::metrics::REACT_SIZE / 2.0 >= bottom,
                    "{density:?} {sender} {words:?}: {} over {bottom}",
                    react.y
                );
            }
        }
    }
}
