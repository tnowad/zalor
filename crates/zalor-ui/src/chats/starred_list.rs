//! The Starred tab: every starred message of every chat in one list, in the chat list's place
//! (the original's `StarMsgList`, `data-id="div_TabStar_StarList"`, PC@13467000).
//!
//! - A title, "Starred messages" (`STR_STARRED_MESSAGES_TT`), and the list newest star first,
//!   grouped under a `DD/MM/YYYY` heading by the day each was **starred**
//!   (`groupMessageByDate(list, true)` groups on `staredDttm`).
//! - A row: the sender's avatar, "name - HH:mm DD/MM/YYYY" (the send time), the message, and a
//!   footer "Chat `<name>`" or "Chat Group `<name>`" (`STR_STAR_CHAT`, `STR_STAR_MSG_GROUP_CONV_NAME`).
//!   Hovering shows a star button on the right that unstars (`STR_TOOLTIP_UNSTAR_MSG`).
//! - Clicking a row jumps to the message in its chat; the right-click menu has "Jump to message"
//!   (`STR_JUMP_TO_MESSAGE`) and "Unstar this message".
//! - Thirty at a time ([`STAR_PAGE`]); the next thirty are added when the list is scrolled to its
//!   end (`_onScroll`: within 10 px of the bottom).
//! - Empty: `STR_STAR_EMPTY_LIST` under a large star.
//!
//! The grouping is a plain function ([`day_groups`]) and tested without a window.

use crate::components::scroll::finger_scroll;
use std::ops::Range;

use chrono::{Datelike, NaiveDate};
use egui::text::LayoutJob;
use egui::{
    Align2, Rect, Response, RichText, Role, ScrollArea, Sense, TextFormat, Ui, WidgetInfo, vec2,
};
use zalor_model::starred::{STAR_PAGE, StarredMessage};
use zalor_model::{ConvId, Conversation, MsgId, State, Timestamp};

use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::{focus_ring, menu_body};
use crate::i18n::t;
use crate::tokens::{radius, size, space, text};
use crate::{avatar, icons, input_mode, theme, time_fmt};

const ROW_HEIGHT: f32 = 88.0;
const HEADING_HEIGHT: f32 = 28.0;
/// `_onScroll`: this close to the end loads the next page.
const LOAD_MORE_WITHIN: f32 = 10.0;

/// What the user did in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StarAction {
    /// Open the chat and scroll to the message.
    Jump(ConvId, MsgId),
    Unstar(ConvId, MsgId),
    /// The header button: manage the collections.
    Collections,
    /// Add a starred message to a collection.
    Collect(Box<StarredMessage>),
}

/// The list's own state: how many are shown and which row was picked last.
#[derive(Debug)]
pub struct StarredList {
    visible: usize,
    selected: Option<(ConvId, MsgId)>,
}

impl Default for StarredList {
    fn default() -> Self {
        Self {
            visible: STAR_PAGE,
            selected: None,
        }
    }
}

/// `items` split into runs that share a day (by `date`), in order. An item whose time has no
/// local date forms its own run.
pub fn day_groups(
    items: &[StarredMessage],
    mut date: impl FnMut(Timestamp) -> Option<NaiveDate>,
) -> Vec<(Option<NaiveDate>, Range<usize>)> {
    let mut groups: Vec<(Option<NaiveDate>, Range<usize>)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let day = date(item.starred_at);
        match groups.last_mut() {
            Some((last, range)) if day.is_some() && *last == day => range.end = i + 1,
            _ => groups.push((day, i..i + 1)),
        }
    }
    groups
}

/// How many rows to show next: thirty more once the view's bottom edge (`bottom`) is within
/// ten pixels of the content's end (`_onScroll`), never more than `len`.
pub fn next_visible(visible: usize, len: usize, bottom: f32, content: f32) -> usize {
    if visible < len && bottom >= content - LOAD_MORE_WITHIN {
        (visible + STAR_PAGE).min(len)
    } else {
        visible
    }
}

/// `DD/MM/YYYY`, the heading's format (`contextDate(.., {date: {type: "DD/MM/YYYY"}})`).
pub fn heading(date: NaiveDate) -> String {
    format!("{:02}/{:02}/{}", date.day(), date.month(), date.year())
}

/// "HH:mm DD/MM/YYYY" (`format: "time-first"`), the time a starred message was sent.
pub fn sent_label(ts: Timestamp) -> String {
    time_fmt::local_date(ts).map_or_else(String::new, |d| {
        format!("{} {}", time_fmt::clock(ts), heading(d))
    })
}

/// The footer: "Chat <name>" or "Chat Group <name>".
fn footer(conv: Option<&Conversation>) -> String {
    let group = conv.is_some_and(Conversation::is_group);
    let name = conv.map_or("", |c| c.name.as_str());
    format!(
        "{} {name}",
        if group {
            t("star.chat_group")
        } else {
            t("star.chat")
        }
    )
    .trim_end()
    .to_owned()
}

impl StarredList {
    /// Draws the title and the list. Returns what the user did.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> Vec<StarAction> {
        let p = theme::palette(ui);
        let mut out = Vec::new();
        ui.add_space(space::XXS);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(t("star.title"))
                    .font(theme::semibold(text::TITLE))
                    .color(p.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if IconButton::new(icons::FOLDER, t("collections.title"))
                    .show(ui)
                    .clicked()
                {
                    out.push(StarAction::Collections);
                }
            });
        });
        ui.add_space(space::S);
        // A hidden chat's stars stay with it.
        let mut items = std::borrow::Cow::Borrowed(state.starred());
        if items.iter().any(|i| state.is_hidden(&i.conv)) {
            items.to_mut().retain(|i| !state.is_hidden(&i.conv));
        }
        if items.is_empty() {
            EmptyState::new(t("star.empty")).icon(icons::STAR).show(ui);
            return out;
        }
        self.visible = self.visible.max(STAR_PAGE).min(items.len());
        let shown = &items[..self.visible];
        let groups = day_groups(shown, time_fmt::local_date);
        let scroll = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (date, range) in &groups {
                if let Some(date) = date {
                    let (rect, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), HEADING_HEIGHT),
                        Sense::hover(),
                    );
                    ui.painter().text(
                        rect.left_center() + vec2(4.0, 0.0),
                        Align2::LEFT_CENTER,
                        heading(*date),
                        theme::semibold(text::CAPTION),
                        p.text_secondary,
                    );
                }
                for item in &shown[range.clone()] {
                    self.row(ui, state, item, &mut out);
                }
            }
        });
        finger_scroll(ui, &scroll);
        let more = next_visible(
            self.visible,
            items.len(),
            scroll.state.clamped_offset().y + scroll.inner_rect.height(),
            scroll.content_size.y,
        );
        if more != self.visible {
            self.visible = more;
            ui.ctx().request_repaint();
        }
        out
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        state: &State,
        item: &StarredMessage,
        out: &mut Vec<StarAction>,
    ) {
        let p = theme::palette(ui);
        // Title, two lines of the message and the chat it is in, as tall as the text is now.
        let small = ui.fonts_mut(|f| f.row_height(&theme::regular(text::SMALL)));
        let caption = ui.fonts_mut(|f| f.row_height(&theme::regular(text::CAPTION)));
        let body_top = 12.0 + small.max(18.0);
        let foot_top = body_top + 2.0 * small + 2.0;
        let height = (foot_top + caption + 6.0).max(ROW_HEIGHT);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let key = (item.conv.clone(), item.server_id.clone());
        let selected = self.selected.as_ref() == Some(&key);
        if selected {
            ui.painter().rect_filled(rect, radius::CARD, p.row_selected);
        } else if response.contains_pointer() {
            ui.painter().rect_filled(rect, radius::CARD, p.row_hover);
        }
        focus_ring(ui, &response, rect, radius::CARD, p.primary);
        let conv = state.conversation(&item.conv);
        let name = state.display_name(&item.sender);
        avatar::Avatar::user(state, &item.sender).paint(
            ui,
            state,
            rect.left_top() + vec2(28.0, 26.0),
            32.0,
        );
        let left = rect.min.x + 52.0;
        let width = (rect.max.x - left - 32.0).max(40.0);
        response.widget_info(|| {
            let label = format!("{name}, {}", crate::system_line::body_line(&item.body));
            WidgetInfo::labeled(Role::Button, true, label)
        });
        // The unstar button's room at the right of the title.
        let side = input_mode::target(ui.ctx(), 24.0);
        let painter = ui.painter();
        let mut title = LayoutJob::single_section(
            format!("{name} - {}", sent_label(item.ts)),
            TextFormat::simple(theme::semibold(text::SMALL), p.text),
        );
        title.wrap = egui::text::TextWrapping::truncate_at_width(
            (rect.max.x - left - side - space::XS).max(40.0),
        );
        let title = painter.layout_job(title);
        painter.galley(egui::pos2(left, rect.min.y + 10.0), title, p.text);
        let mut job = LayoutJob::single_section(
            crate::system_line::body_line(&item.body),
            TextFormat::simple(theme::regular(text::SMALL), p.text),
        );
        job.wrap.max_width = width;
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('\u{2026}');
        let body = painter.layout_job(job);
        painter.galley(egui::pos2(left, rect.min.y + body_top), body, p.text);
        let mut foot = LayoutJob::single_section(
            footer(conv),
            TextFormat::simple(theme::regular(text::CAPTION), p.text_secondary),
        );
        foot.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let foot = painter.layout_job(foot);
        painter.galley(
            egui::pos2(left, rect.max.y - caption - 6.0),
            foot,
            p.text_secondary,
        );

        let unstarred = unstar_button(ui, rect, &response);
        if unstarred {
            out.push(StarAction::Unstar(
                item.conv.clone(),
                item.server_id.clone(),
            ));
        }
        if response.clicked() && !unstarred {
            self.selected = Some(key.clone());
            out.push(StarAction::Jump(item.conv.clone(), item.server_id.clone()));
        }
        response.context_menu(|ui| {
            menu_body(ui, |ui| {
                if crate::components::menu::entry(ui, crate::icons::CHAT_CIRCLE, t("star.jump"))
                    .clicked()
                {
                    self.selected = Some(key.clone());
                    out.push(StarAction::Jump(item.conv.clone(), item.server_id.clone()));
                    ui.close();
                }
                if crate::components::menu::entry(ui, crate::icons::FOLDER, t("collections.add"))
                    .clicked()
                {
                    out.push(StarAction::Collect(Box::new(item.clone())));
                    ui.close();
                }
                if crate::components::menu::entry(ui, crate::icons::STAR, t("msg.unstar")).clicked()
                {
                    out.push(StarAction::Unstar(
                        item.conv.clone(),
                        item.server_id.clone(),
                    ));
                    ui.close();
                }
            });
        });
    }
}

/// The unstar button at the row's top right, and whether it was pressed. It is always there for
/// the keyboard to reach, and painted while the row or the button is hovered or focused, or
/// under a finger.
fn unstar_button(ui: &mut Ui, row: Rect, response: &Response) -> bool {
    let p = theme::palette(ui);
    let side = input_mode::target(ui.ctx(), 24.0);
    let area = Rect::from_min_size(
        row.right_top() + vec2(-side - space::XS, space::XS),
        vec2(side, side),
    );
    let button = ui
        .interact(area, response.id.with("unstar"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("msg.unstar"));
    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, t("msg.unstar")));
    let shown = input_mode::is_touch(ui.ctx())
        || response.contains_pointer()
        || response.has_focus()
        || button.has_focus()
        || response.context_menu_opened();
    if shown {
        if button.hovered() {
            ui.painter().rect_filled(area, radius::CONTROL, p.row_hover);
        }
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            icons::STAR,
            theme::regular(size::ICON),
            p.primary,
        );
        focus_ring(ui, &button, area, radius::CONTROL, p.primary);
    }
    button.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, MessageBody, UserId};

    fn item(id: &str, starred_ms: i64) -> StarredMessage {
        StarredMessage {
            encrypted: false,
            conv: ConvId::new("a"),
            server_id: MsgId::new(id),
            sender: UserId::new("bob"),
            outgoing: false,
            ts: Timestamp(starred_ms),
            body: MessageBody::Text(format!("text {id}")),
            starred_at: Timestamp(starred_ms),
        }
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn groups_follow_the_day_of_the_star() {
        let items = vec![item("1", 3), item("2", 2), item("3", 1), item("4", 0)];
        // Times 3 and 2 fall on one day, 1 and 0 on the day before.
        let groups = day_groups(&items, |ts| {
            Some(if ts.millis() >= 2 {
                day(2026, 12, 7)
            } else {
                day(2026, 12, 6)
            })
        });
        assert_eq!(
            groups,
            vec![
                (Some(day(2026, 12, 7)), 0..2),
                (Some(day(2026, 12, 6)), 2..4)
            ]
        );
        assert!(day_groups(&[], |_| None).is_empty());
    }

    #[test]
    fn an_item_without_a_date_is_alone() {
        let items = vec![item("1", 1), item("2", 2)];
        let groups = day_groups(&items, |_| None);
        assert_eq!(groups, vec![(None, 0..1), (None, 1..2)]);
    }

    #[test]
    fn the_heading_is_day_month_year() {
        assert_eq!(heading(day(2026, 1, 5)), "05/01/2026");
        assert_eq!(heading(day(2026, 12, 31)), "31/12/2026");
    }

    #[test]
    fn the_footer_names_the_kind_of_chat() {
        use zalor_model::ConversationKind;
        let direct = Conversation::new(
            ConvId::new("u"),
            ConversationKind::Direct {
                peer: UserId::new("u"),
            },
            "Bob",
        );
        let group = Conversation::new(
            ConvId::new("g"),
            ConversationKind::Group { member_count: 3 },
            "Team",
        );
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(footer(Some(&direct)), "Chat Bob");
            assert_eq!(footer(Some(&group)), "Chat Group Team");
            assert_eq!(footer(None), "Chat");
        });
        crate::i18n::with_lang(crate::i18n::Lang::Vi, || {
            assert_eq!(footer(Some(&group)), "Chat Nhóm Team");
        });
    }

    /// A signed-in state with `n` starred messages in one chat.
    fn starred_state(n: usize) -> State {
        use zalor_model::{ConversationKind, IncomingMessage, Reactions};
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("a");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("bob"),
            },
            "Bob",
        )]));
        let messages: Vec<IncomingMessage> = (0..n)
            .map(|i| IncomingMessage {
                server_id: MsgId::new(format!("m{i}")),
                local_id: None,
                sender: UserId::new("bob"),
                ts: Timestamp(1_700_000_000_000 + i64::try_from(i).unwrap()),
                body: MessageBody::Text(format!("starred text {i}")),
                reactions: Reactions::default(),
            })
            .collect();
        s.apply(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages,
            has_older: false,
        });
        for i in 0..n {
            let uid = s
                .messages(&conv)
                .unwrap()
                .by_server_id(&MsgId::new(format!("m{i}")))
                .unwrap()
                .uid;
            assert!(s.set_starred(
                &conv,
                uid,
                true,
                Timestamp(1_700_100_000_000 + i64::try_from(i).unwrap())
            ));
        }
        s
    }

    #[test]
    fn paging_adds_thirty_near_the_end() {
        assert_eq!(next_visible(30, 70, 500.0, 2000.0), 30, "far from the end");
        assert_eq!(next_visible(30, 70, 1991.0, 2000.0), 60, "within 10 px");
        assert_eq!(
            next_visible(60, 70, 2000.0, 2000.0),
            70,
            "capped at the list"
        );
        assert_eq!(next_visible(30, 30, 2000.0, 2000.0), 30, "nothing more");
    }

    #[test]
    fn a_filled_list_draws_headless() {
        let s = starred_state(70);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut list = StarredList::default();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                // Nobody clicked: nothing happens.
                assert!(list.show(ui, &s).is_empty());
            });
            out.textures_delta.clear();
        }
        assert!(list.visible >= STAR_PAGE && list.visible <= 70);
        assert_eq!(s.starred().len(), 70);
        // The newest star is first.
        assert_eq!(s.starred()[0].server_id, MsgId::new("m69"));
    }

    #[test]
    fn the_empty_list_draws_headless_in_both_themes() {
        let s = starred_state(0);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut list = StarredList::default();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(list.show(ui, &s).is_empty());
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn the_row_menu_fits() {
        let menus = crate::menu_check::menus_fit("starred", 1, || {
            let state = starred_state(3);
            let mut list = StarredList::default();
            move |ui: &mut Ui| {
                list.show(ui, &state);
            }
        });
        crate::menu_check::assert_opens(&menus, "Unstar");
    }
}
