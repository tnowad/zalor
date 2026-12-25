//! The notification center: the "Message filtering" page that replaces the chat list, with a
//! "Mention" tab and an "Emotion" tab (the original's `NOTIFY_TAB`, class `Al`, PC@13449300).
//!
//! - **Where it lives.** Not on the rail. Focusing the search box (nothing typed) shows the
//!   "Message filtering" header with two chips, "Mention" and "Emotion" (`Bd`, PC@13637900,
//!   `STR_MESSAGE_FILTERING`, `STR_TOOLTIP_MENTION_GROUP`, `STR_EMOTE_NOTIFICATION_TAB`); a chip
//!   opens the page on that tab ([`entry_chips`]). The page's back arrow returns to the chat list.
//! - **Tabs.** Mention = mentions of you and `@All`; Emotion = reactions on your messages
//!   ([`zalor_model::notices`]). The original also lists important / urgent messages in Mention
//!   and has an `@You` / `@All` / unread filter object that no screen ever draws
//!   (`STR_FILTER_NOTIFICATION_TAB`, `STR_ALL_NOTFICATION_TAB`, `STR_MENTION_ME_FILTER` are in the
//!   language files only), so there is no filter row here either.
//! - **Rows.** The sender's (Mention) or last reactor's (Emotion) avatar with the notice icon,
//!   the chat's name, the clock time, and the message text on one line, bold with a blue dot
//!   while unread. Day headings between days, newest first. Empty tabs show their notice and
//!   "Please check back later.".
//! - **Click.** Marks the row read and jumps to the message in its chat. The right-click menu
//!   has "Jump to message", "Mark as read" (only while unread) and "Delete" (the original deletes
//!   the message for you).
//! - **Paging.** Mention shows [`MENTION_PAGE`] rows and adds that many when the list is scrolled
//!   to within 100 px of its end (`shouldLoadMore`: `scrollTop > scrollHeight - clientHeight -
//!   100`). Emotion has no more pages (`loadMoreReactdMsg` resolves empty).

use crate::components::scroll::finger_scroll;
use std::ops::Range;

use chrono::NaiveDate;
use egui::text::LayoutJob;
use egui::{Align2, CornerRadius, Pos2, RichText, Role, ScrollArea, Sense, Ui, WidgetInfo, vec2};
use zalor_model::notices::{MENTION_PAGE, MentionNotice, NoticeKind, ReactionNotice};
use zalor_model::writing::WritingOp;
use zalor_model::{ConvId, MsgId, State, Timestamp, UserId};

use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::{focus_ring, menu_body, tabs};
use crate::composer::Draft;
use crate::i18n::t;
use crate::input_mode;
use crate::tokens::{radius, size, space, text};
use crate::writing::panel::{self, Done, Schedule};
use crate::{avatar, emoji_art, icons, theme, time_fmt};

const ROW_HEIGHT: f32 = 64.0;
const HEADING_HEIGHT: f32 = 30.0;
const AVATAR: f32 = 40.0;
/// `shouldLoadMore`: this close to the end loads the next page.
const LOAD_MORE_WITHIN: f32 = 100.0;

/// The page's two tabs (`NOTIFICATION_TAB.IMPORTANT_TAB` / `OTHERS_TAB`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotiTab {
    #[default]
    Mention,
    Emotion,
}

/// What the user did on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotiAction {
    /// Open the chat and scroll to the message (the row is marked read first).
    Jump(ConvId, MsgId),
    MarkMentionRead(ConvId, MsgId),
    MarkReactionRead(ConvId, MsgId),
    /// Delete the message for the account only, and drop its rows.
    Delete(ConvId, MsgId),
    /// Something done in the list of planned messages.
    Writing(Box<WritingOp>),
    /// The back arrow.
    Back,
}

/// The page's own state.
#[derive(Debug, Default)]
pub struct NotiCenter {
    tab: NotiTab,
    /// Rows of the Mention tab shown so far.
    visible: usize,
    selected: Option<(ConvId, MsgId)>,
    /// The list of planned messages is open, and the one given a new time.
    planned: bool,
    schedule: Option<Schedule>,
}

/// Runs of `times` (newest first) that fall on one local day, in order. A time without a local
/// date forms its own run.
pub fn day_runs(
    times: &[Timestamp],
    mut date: impl FnMut(Timestamp) -> Option<NaiveDate>,
) -> Vec<(Option<NaiveDate>, Range<usize>)> {
    let mut runs: Vec<(Option<NaiveDate>, Range<usize>)> = Vec::new();
    for (i, ts) in times.iter().enumerate() {
        let day = date(*ts);
        match runs.last_mut() {
            Some((last, range)) if day.is_some() && *last == day => range.end = i + 1,
            _ => runs.push((day, i..i + 1)),
        }
    }
    runs
}

/// How many Mention rows to show next: [`MENTION_PAGE`] more once the view's bottom edge
/// (`bottom`) is within 100 px of the content's end, never more than `len`.
pub fn next_visible(visible: usize, len: usize, bottom: f32, content: f32) -> usize {
    if visible < len && bottom >= content - LOAD_MORE_WITHIN {
        (visible + MENTION_PAGE).min(len)
    } else {
        visible.min(len)
    }
}

/// Whether the chips under the focused search box show: nothing typed, and the box focused (or
/// the click that moved the focus away is still down, so the chip it lands on still takes it).
#[allow(
    clippy::fn_params_excessive_bools,
    reason = "four plain facts of one frame"
)]
pub fn entry_shown(search_empty: bool, focused: bool, pointer_down: bool, held: bool) -> bool {
    search_empty && (focused || (held && pointer_down))
}

/// The "Message filtering" header and its two chips (`Bd`). Returns the tab a chip opened.
pub fn entry_chips(ui: &mut Ui) -> Option<NotiTab> {
    let p = theme::palette(ui);
    let mut opened = None;
    ui.add_space(space::L);
    ui.label(
        RichText::new(t("noti.filtering"))
            .font(theme::semibold(text::SMALL))
            .color(p.text_secondary),
    );
    ui.add_space(space::M);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        for (tab, key) in [
            (NotiTab::Mention, "noti.mention"),
            (NotiTab::Emotion, "noti.emotion"),
        ] {
            let galley =
                ui.painter()
                    .layout_no_wrap(t(key).to_owned(), theme::regular(text::SMALL), p.text);
            let height = input_mode::target(ui.ctx(), size::CONTROL);
            let (rect, response) =
                ui.allocate_exact_size(vec2(galley.size().x + 24.0, height), Sense::click());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, t(key)));
            let fill = if response.hovered() {
                p.row_hover
            } else {
                p.input_bg
            };
            let corner = CornerRadius::from(radius::PILL);
            ui.painter().rect_filled(rect, corner, fill);
            focus_ring(ui, &response, rect, corner, p.primary);
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, p.text);
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                opened = Some(tab);
            }
        }
    });
    opened
}

impl NotiCenter {
    /// Opens the page on `tab`.
    pub fn open(&mut self, tab: NotiTab) {
        self.tab = tab;
        self.visible = MENTION_PAGE;
        self.selected = None;
    }

    /// Draws the page. Returns what the user did.
    pub fn show(&mut self, ui: &mut Ui, state: &State, now: Timestamp) -> Vec<NotiAction> {
        let p = theme::palette(ui);
        let mut out = Vec::new();
        ui.add_space(space::XXS);
        ui.horizontal(|ui| {
            if IconButton::new(icons::CARET_LEFT, t("conv.back"))
                .size(24.0)
                .show(ui)
                .clicked()
            {
                out.push(NotiAction::Back);
            }
            ui.label(
                RichText::new(t("noti.filtering"))
                    .font(theme::semibold(text::TITLE))
                    .color(p.text),
            );
        });
        ui.add_space(space::S);
        self.tabs(ui);
        ui.add_space(space::XS);
        self.planned_windows(ui.ctx(), state, now, &mut out);
        match self.tab {
            NotiTab::Mention => self.mention_tab(ui, state, &mut out),
            NotiTab::Emotion => self.emotion_tab(ui, state, now, &mut out),
        }
        out
    }

    fn tabs(&mut self, ui: &mut Ui) {
        let both = [
            (NotiTab::Mention, t("noti.mention")),
            (NotiTab::Emotion, t("noti.emotion")),
        ];
        let was = self.tab;
        if tabs::show(ui, "noti-tabs", &both, &mut self.tab) && was == NotiTab::Emotion {
            self.visible = MENTION_PAGE;
        }
    }

    fn mention_tab(&mut self, ui: &mut Ui, state: &State, out: &mut Vec<NotiAction>) {
        // Hidden chats stay behind their PIN here too.
        let items: Vec<&MentionNotice> = state
            .mention_notices()
            .iter()
            .filter(|n| !state.is_hidden(&n.conv))
            .collect();
        self.held_rows(ui, state);
        if items.is_empty() {
            empty(ui, "noti.empty_mention", icons::CHAT_CIRCLE_TEXT);
            return;
        }
        self.visible = self.visible.max(MENTION_PAGE).min(items.len());
        let shown = &items[..self.visible];
        let times: Vec<Timestamp> = shown.iter().map(|n| n.ts).collect();
        let runs = day_runs(&times, time_fmt::local_date);
        let scroll = ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("zalor-noti-mentions")
            .show(ui, |ui| {
                for (date, range) in &runs {
                    heading(ui, *date);
                    for item in &shown[range.clone()] {
                        self.mention_row(ui, state, item, out);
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
    }

    /// The planned messages that wait for the person, above the mentions.
    fn held_rows(&mut self, ui: &mut Ui, state: &State) {
        let held: Vec<_> = panel::listed(state).filter(|p| p.is_held()).collect();
        if held.is_empty() {
            return;
        }
        ui.label(
            RichText::new(t("writing.held_heading"))
                .font(theme::semibold(text::SMALL))
                .color(theme::palette(ui).text_secondary),
        );
        // A few; the rest are in the list they open.
        for p in held.iter().take(3) {
            let name = state.conversation(&p.conv).map_or("", |c| c.name.as_str());
            let why = panel::status(state, p);
            let id = egui::Id::unique(("noti-planned", p.id));
            if ListRow::new(id, name).subtitle(&why).show(ui).clicked() {
                self.planned = true;
            }
        }
        ui.separator();
    }

    fn planned_windows(
        &mut self,
        ctx: &egui::Context,
        state: &State,
        now: Timestamp,
        out: &mut Vec<NotiAction>,
    ) {
        let mut done = Vec::new();
        if self.planned {
            let (open, reschedule) = panel::planned(ctx, state, &mut done);
            self.planned = open;
            if let Some(id) = reschedule {
                self.schedule = Some(Schedule::new(Some(id)));
            }
        }
        if let Some(schedule) = &mut self.schedule {
            // A new time for a planned one: the draft is not touched.
            let (conv, mut draft) = (ConvId::new(""), Draft::default());
            if !schedule.show(ctx, &conv, &mut draft, now, false, &mut done) {
                self.schedule = None;
            }
        }
        out.extend(done.into_iter().filter_map(|d| match d {
            Done::Op(op) => Some(NotiAction::Writing(Box::new(op))),
            Done::Insert(_) => None,
        }));
    }

    fn emotion_tab(
        &mut self,
        ui: &mut Ui,
        state: &State,
        now: Timestamp,
        out: &mut Vec<NotiAction>,
    ) {
        let mut items = state.reaction_notices(now);
        items.retain(|n| !state.is_hidden(&n.conv));
        if items.is_empty() {
            empty(ui, "noti.empty_emotion", icons::SMILEY);
            return;
        }
        let times: Vec<Timestamp> = items.iter().map(|n| n.updated).collect();
        let runs = day_runs(&times, time_fmt::local_date);
        let scrolled = ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("zalor-noti-emotions")
            .show(ui, |ui| {
                for (date, range) in &runs {
                    heading(ui, *date);
                    for item in &items[range.clone()] {
                        self.reaction_row(ui, state, item, out);
                    }
                }
            });
        finger_scroll(ui, &scrolled);
    }

    fn mention_row(
        &mut self,
        ui: &mut Ui,
        state: &State,
        item: &MentionNotice,
        out: &mut Vec<NotiAction>,
    ) {
        let unread = state.mention_unread(item);
        let key = (item.conv.clone(), item.server_id.clone());
        let r = Row {
            conv: &item.conv,
            msg: &item.server_id,
            who: &item.sender,
            time: item.ts,
            text: crate::system_line::body_line(&item.body),
            unread,
            icon: Icon::Mention(item.kind),
            deletable: true,
        };
        let acts = self.row(ui, state, &r, &key);
        for act in acts {
            match act {
                RowAct::Open => {
                    out.push(NotiAction::MarkMentionRead(key.0.clone(), key.1.clone()));
                    out.push(NotiAction::Jump(key.0.clone(), key.1.clone()));
                }
                RowAct::MarkRead => {
                    out.push(NotiAction::MarkMentionRead(key.0.clone(), key.1.clone()));
                }
                RowAct::Delete => out.push(NotiAction::Delete(key.0.clone(), key.1.clone())),
            }
        }
    }

    fn reaction_row(
        &mut self,
        ui: &mut Ui,
        state: &State,
        item: &ReactionNotice,
        out: &mut Vec<NotiAction>,
    ) {
        let key = (item.conv.clone(), item.server_id.clone());
        let r = Row {
            conv: &item.conv,
            msg: &item.server_id,
            who: &item.reactor,
            time: item.updated,
            text: crate::system_line::body_line(&item.body),
            unread: item.unread,
            icon: Icon::Reaction(&item.icon),
            deletable: true,
        };
        let acts = self.row(ui, state, &r, &key);
        for act in acts {
            match act {
                RowAct::Open => {
                    out.push(NotiAction::MarkReactionRead(key.0.clone(), key.1.clone()));
                    out.push(NotiAction::Jump(key.0.clone(), key.1.clone()));
                }
                RowAct::MarkRead => {
                    out.push(NotiAction::MarkReactionRead(key.0.clone(), key.1.clone()));
                }
                RowAct::Delete => out.push(NotiAction::Delete(key.0.clone(), key.1.clone())),
            }
        }
    }

    /// One row (`lo` item): returns what the click or menu asked for.
    fn row(
        &mut self,
        ui: &mut Ui,
        state: &State,
        r: &Row<'_>,
        key: &(ConvId, MsgId),
    ) -> Vec<RowAct> {
        let p = theme::palette(ui);
        let mut acts = Vec::new();
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
        let selected = self.selected.as_ref() == Some(key);
        if selected {
            ui.painter().rect_filled(rect, radius::CARD, p.row_selected);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, radius::CARD, p.row_hover);
        }
        focus_ring(ui, &response, rect, radius::CARD, p.primary);
        let centre = rect.left_center() + vec2(8.0 + AVATAR / 2.0, 0.0);
        avatar::Avatar::user(state, r.who).paint(ui, state, centre, AVATAR);
        r.icon
            .paint(ui, centre + vec2(AVATAR / 2.0 - 4.0, AVATAR / 2.0 - 4.0));
        let left = rect.min.x + 8.0 + AVATAR + 10.0;
        let right = rect.max.x - 10.0;
        let name = state
            .conversation(r.conv)
            .map_or("", |c| c.name.as_str())
            .to_owned();
        response.widget_info(|| {
            let label = format!("{name}, {}, {}", r.text, time_fmt::clock(r.time));
            let mut info = WidgetInfo::labeled(Role::Button, true, label);
            info.selected = selected.then_some(true);
            info
        });
        let painter = ui.painter();
        let time = painter.layout_no_wrap(
            time_fmt::clock(r.time),
            theme::regular(text::CAPTION),
            p.text_secondary,
        );
        let time_w = time.size().x;
        painter.galley(
            Pos2::new(right - time_w, rect.min.y + 12.0),
            time,
            p.text_secondary,
        );
        let title = painter.layout(
            name,
            theme::semibold(text::BODY),
            p.text,
            (right - left - time_w - 8.0).max(40.0),
        );
        painter.galley(Pos2::new(left, rect.min.y + 10.0), title, p.text);
        let (font, color) = if r.unread {
            (theme::semibold(text::SMALL), p.text)
        } else {
            (theme::regular(text::SMALL), p.text_secondary)
        };
        let dot = if r.unread { 16.0 } else { 0.0 };
        let mut job: LayoutJob = emoji_art::single_line(&r.text, font, color);
        job.wrap.max_width = (right - left - dot).max(40.0);
        job.wrap.overflow_character = Some('\u{2026}');
        let body = painter.layout_job(job);
        emoji_art::paint_galley(painter, Pos2::new(left, rect.min.y + 34.0), &body, color);
        if r.unread {
            painter.circle_filled(Pos2::new(right - 5.0, rect.min.y + 42.0), 5.0, p.primary);
        }
        if response.clicked() {
            self.selected = Some(key.clone());
            acts.push(RowAct::Open);
        }
        response.context_menu(|ui| {
            menu_body(ui, |ui| {
                if crate::components::menu::entry(ui, crate::icons::CHAT_CIRCLE, t("star.jump"))
                    .clicked()
                {
                    self.selected = Some(key.clone());
                    acts.push(RowAct::Open);
                    ui.close();
                }
                if r.unread
                    && crate::components::menu::entry(ui, crate::icons::CHECK, t("noti.mark_read"))
                        .clicked()
                {
                    acts.push(RowAct::MarkRead);
                    ui.close();
                }
                if r.deletable
                    && crate::components::menu::danger(ui, crate::icons::X, t("noti.delete"))
                        .clicked()
                {
                    acts.push(RowAct::Delete);
                    ui.close();
                }
            });
        });
        let _ = r.msg;
        acts
    }
}

struct Row<'a> {
    conv: &'a ConvId,
    msg: &'a MsgId,
    who: &'a UserId,
    time: Timestamp,
    text: String,
    unread: bool,
    icon: Icon<'a>,
    deletable: bool,
}

enum Icon<'a> {
    Mention(NoticeKind),
    Reaction(&'a str),
}

enum RowAct {
    Open,
    MarkRead,
    Delete,
}

impl Icon<'_> {
    /// The small round badge on the avatar's corner: an "@" for a mention, the icon for a
    /// reaction (`noti-tab-icon-mention`, `noti-tab-icon reaction`).
    fn paint(&self, ui: &Ui, at: Pos2) {
        let p = theme::palette(ui);
        let painter = ui.painter();
        match self {
            Self::Mention(kind) => {
                painter.circle_filled(at, 9.0, p.primary_fill);
                painter.text(
                    at,
                    Align2::CENTER_CENTER,
                    if *kind == NoticeKind::All { "@A" } else { "@" },
                    theme::semibold(if *kind == NoticeKind::All {
                        8.0
                    } else {
                        text::BADGE
                    }),
                    crate::tokens::overlay::FG,
                );
            }
            Self::Reaction(icon) => {
                painter.circle_filled(at, 10.0, p.surface);
                painter.circle_stroke(at, 10.0, egui::Stroke::new(1.0, p.divider));
                let job = emoji_art::single_line(icon, theme::regular(text::CAPTION), p.text);
                let galley = painter.layout_job(job);
                emoji_art::paint_galley(painter, at - galley.size() / 2.0, &galley, p.text);
            }
        }
    }
}

/// A day heading (`tab-date`): "Today", "Yesterday", or the date.
fn heading(ui: &mut Ui, date: Option<NaiveDate>) {
    let Some(date) = date else { return };
    let p = theme::palette(ui);
    let today = time_fmt::local_date(time_fmt::now()).unwrap_or(date);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEADING_HEIGHT), Sense::hover());
    ui.painter().text(
        rect.left_center() + vec2(8.0, 0.0),
        Align2::LEFT_CENTER,
        time_fmt::day_label(date, today),
        theme::semibold(text::CAPTION),
        p.text_secondary,
    );
}

/// An empty tab: a large icon, the tab's notice and "Please check back later."
fn empty(ui: &mut Ui, key: &'static str, glyph: &str) {
    EmptyState::new(t(key))
        .detail(t("noti.check_later"))
        .icon(glyph)
        .show(ui);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, Mention,
        MentionKind, MessageBody, Reactions, RichText as ModelRich,
    };

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn runs_follow_the_day() {
        let times = [Timestamp(3), Timestamp(2), Timestamp(1), Timestamp(0)];
        let runs = day_runs(&times, |ts| {
            Some(if ts.millis() >= 2 {
                day(2026, 12, 7)
            } else {
                day(2026, 12, 6)
            })
        });
        assert_eq!(
            runs,
            vec![
                (Some(day(2026, 12, 7)), 0..2),
                (Some(day(2026, 12, 6)), 2..4)
            ]
        );
        assert!(day_runs(&[], |_| None).is_empty());
        assert_eq!(
            day_runs(&[Timestamp(1), Timestamp(2)], |_| None),
            vec![(None, 0..1), (None, 1..2)]
        );
    }

    #[test]
    fn paging_adds_a_page_within_a_hundred_pixels_of_the_end() {
        assert_eq!(next_visible(50, 120, 500.0, 2000.0), 50);
        assert_eq!(next_visible(50, 120, 1900.0, 2000.0), 100);
        assert_eq!(next_visible(100, 120, 2000.0, 2000.0), 120);
        assert_eq!(next_visible(50, 50, 2000.0, 2000.0), 50);
    }

    #[test]
    fn the_chips_show_while_focused_or_a_click_is_landing() {
        assert!(entry_shown(true, true, false, false));
        assert!(!entry_shown(false, true, false, false), "text typed");
        assert!(!entry_shown(true, false, false, true), "released elsewhere");
        assert!(entry_shown(true, false, true, true), "focus lost mid-click");
        assert!(!entry_shown(true, false, true, false));
    }

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("g"),
            ConversationKind::Group { member_count: 3 },
            "Team",
        )]));
        for i in 0..60 {
            s.apply(ClientEvent::MessageReceived {
                conv: ConvId::new("g"),
                message: IncomingMessage {
                    server_id: MsgId::new(format!("m{i}")),
                    local_id: None,
                    sender: UserId::new("bob"),
                    ts: Timestamp(1_700_000_000_000 + i64::from(i)),
                    body: MessageBody::RichText(ModelRich {
                        text: format!("@Me look {i}"),
                        mentions: vec![Mention {
                            uid: "me".into(),
                            pos: 0,
                            len: 3,
                            kind: MentionKind::User,
                        }],
                        ..ModelRich::default()
                    }),
                    reactions: Reactions::default(),
                },
            });
        }
        s
    }

    #[test]
    fn the_page_draws_headless_in_both_themes_on_both_tabs() {
        let s = state();
        assert_eq!(s.mention_notices().len(), 60);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut page = NotiCenter::default();
        for tab in [NotiTab::Mention, NotiTab::Emotion] {
            page.open(tab);
            for theme in [egui::Theme::Light, egui::Theme::Dark] {
                ctx.set_theme(theme);
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    assert!(page.show(ui, &s, time_fmt::now()).is_empty());
                });
                out.textures_delta.clear();
            }
        }
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(entry_chips(ui), None);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn the_row_menu_fits() {
        let menus = crate::menu_check::menus_fit("notification centre", 1, || {
            let state = state();
            let mut page = NotiCenter::default();
            move |ui: &mut Ui| {
                page.show(ui, &state, time_fmt::now());
            }
        });
        crate::menu_check::assert_opens(&menus, "Mark as read");
    }
}
