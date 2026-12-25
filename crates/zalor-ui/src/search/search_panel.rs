//! The global search results: contacts, groups and messages, with the matched words
//! highlighted (`docs/re/chat-list-actions.md` §9). Replaces the chat list while the search
//! field has text.

use std::collections::HashMap;
use std::ops::Range;

use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, CornerRadius, Pos2, Rect, Role, Sense, TextFormat, Ui, WidgetInfo, vec2};
use zalor_model::list_actions::SearchScope;
use zalor_model::search::{MessageHit, NameHit, SearchResults};
use zalor_model::{ConvId, MsgId, State, Timestamp, UserId};

use crate::i18n::{t, tf};

use crate::avatar::Avatar;
use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::components::{focus_ring, tabs};
use crate::theme::{self, Palette};
use crate::tokens::{radius, space, text};
use crate::{input_mode, time_fmt};

const ROW_HEIGHT: f32 = 56.0;
const AVATAR: f32 = 36.0;
const HEADER_HEIGHT: f32 = 30.0;
/// People and groups shown before "Show all".
const COLLAPSED: usize = 5;

/// What a click on a result opens.
#[derive(Clone, PartialEq, Eq)]
pub enum SearchPick {
    /// "Search in": narrow the messages to this conversation (`None` shows all again).
    Narrow(Option<ConvId>),
    /// A conversation, and the message to scroll to for a message hit.
    Conv { conv: ConvId, msg: Option<MsgId> },
    /// A person with no chat yet: [`zalor_model::State::open_direct`] makes one.
    Person {
        user: UserId,
        name: String,
        avatar: Option<String>,
    },
}

zalo_redact::redacted_debug!(
    enum SearchPick {
        Narrow,
        Conv,
        Person,
    }
);

/// What the arrow keys and Enter asked of the results this frame.
#[derive(Clone, Copy, Default)]
pub struct Keys {
    pub up: bool,
    pub down: bool,
    pub enter: bool,
}

/// What is known of the search beside its results, for the lines above and in place of them.
#[derive(Default)]
pub struct Told {
    /// What is on this device has not answered yet.
    pub searching: bool,
    /// What it looked through.
    pub scope: Option<SearchScope>,
    /// The words and filters, as the user would say them.
    pub asked: String,
    /// The last page of results is shown: scrolling gets no more.
    pub capped: bool,
}

/// Which sections the user expanded, and where the keys are.
#[derive(Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent section states")]
pub struct SearchPanel {
    contacts_open: bool,
    groups_open: bool,
    /// The "Files" tab is selected (`STR_SEARCH_RESULTS_TAB_FILE`): only file messages, with the
    /// type filter; otherwise "All results".
    pub files: bool,
    /// The conversation the messages are narrowed to.
    pub only: Option<ConvId>,
    /// The row the keys are on, among those drawn last.
    selected: Option<usize>,
    /// The selected row has moved and is to be scrolled to.
    reveal: bool,
    /// What the rows drawn last open, in their order.
    rows: Vec<SearchPick>,
    /// The message results, newest drawn first, and the one opened last: F3 goes on from it.
    messages: Vec<(ConvId, MsgId, Timestamp)>,
    opened: Option<usize>,
    /// The line under the messages was on screen last frame and there is more to show.
    pub at_end: bool,
}

/// The rows of one frame as they are drawn.
struct Rows<'a> {
    selected: Option<usize>,
    reveal: bool,
    picks: &'a mut Vec<SearchPick>,
    picked: Option<SearchPick>,
}

impl Rows<'_> {
    /// Adds a row that opens `pick`, and says whether the keys are on it.
    fn add(&mut self, pick: SearchPick) -> bool {
        self.picks.push(pick);
        self.selected == Some(self.picks.len() - 1)
    }

    /// The row just added was drawn at `rect` and maybe clicked.
    fn drawn(&mut self, ui: &Ui, rect: Rect, clicked: bool) {
        if clicked {
            self.picked = self.picks.last().cloned();
        }
        if self.reveal && self.selected == self.picks.len().checked_sub(1) {
            ui.scroll_to_rect(rect, None);
        }
    }
}

/// The hits by conversation, the conversations in the order of their first hit.
fn grouped<'a>(hits: &[&'a MessageHit]) -> Vec<Vec<&'a MessageHit>> {
    let mut at: HashMap<&ConvId, usize> = HashMap::new();
    let mut groups: Vec<Vec<&MessageHit>> = Vec::new();
    for hit in hits {
        let group = *at.entry(&hit.conv).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(hit);
    }
    groups
}

impl SearchPanel {
    /// Draws the results. Returns the result clicked, or chosen with the keys.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &State,
        results: &SearchResults,
        told: &Told,
        keys: Keys,
    ) -> Option<SearchPick> {
        let before = self.files;
        self.tabs(ui, results);
        if before != self.files {
            self.selected = None;
        }
        // The keys move among the rows drawn last frame.
        let last = self.rows.len().checked_sub(1);
        if let Some(last) = last {
            if keys.down {
                self.selected = Some(self.selected.map_or(0, |i| (i + 1).min(last)));
            }
            if keys.up {
                self.selected = Some(self.selected.map_or(0, |i| i.saturating_sub(1)));
            }
            self.reveal |= keys.up || keys.down;
        }
        if keys.enter
            && let Some(pick) = self.rows.get(self.selected.unwrap_or(0)).cloned()
        {
            self.note(&pick);
            return Some(pick);
        }
        let hits: Vec<&MessageHit> = results
            .messages
            .iter()
            .filter(|m| !self.files || m.file_name.is_some())
            .collect();
        self.rows.clear();
        self.messages.clear();
        let nothing = if self.files {
            hits.is_empty()
        } else {
            results.is_empty() && self.only.is_none()
        };
        if nothing {
            empty(ui, told);
            return None;
        }
        let mut drawn = std::mem::take(&mut self.rows);
        let mut rows = Rows {
            selected: self.selected,
            reveal: std::mem::take(&mut self.reveal),
            picks: &mut drawn,
            picked: None,
        };
        // The caller scrolls: the filters above go up with the results on a short window.
        if !self.files {
            self.names(ui, state, results, &mut rows);
        }
        self.message_groups(ui, state, results, &hits, &mut rows);
        self.at_end = false;
        if told.searching {
            line(ui, t("find.searching"));
        } else if !hits.is_empty() {
            self.at_end = self.count_line(ui, results, hits.len(), told);
        }
        let picked = rows.picked;
        self.rows = drawn;
        if let Some(pick) = &picked {
            self.note(pick);
        }
        picked
    }

    fn names(&mut self, ui: &mut Ui, state: &State, results: &SearchResults, rows: &mut Rows) {
        let sections = [
            (
                t("search.contacts"),
                &results.contacts,
                &mut self.contacts_open,
            ),
            (t("search.groups"), &results.groups, &mut self.groups_open),
        ];
        for (title, hits, open) in sections {
            if hits.is_empty() {
                continue;
            }
            let more = hits.len() > COLLAPSED;
            if let Some(toggle) = header(ui, title, hits.len(), more.then_some(*open)) {
                *open = toggle;
            }
            let shown = if *open { hits.len() } else { COLLAPSED };
            for hit in hits.iter().take(shown) {
                let Some(pick) = name_pick(hit) else {
                    continue;
                };
                let selected = rows.add(pick);
                let (rect, clicked) = name_row(ui, state, hit, selected);
                rows.drawn(ui, rect, clicked);
            }
        }
    }

    /// The messages under the chat they are in, with how many matched there; the chat's line
    /// narrows the search to it.
    fn message_groups(
        &mut self,
        ui: &mut Ui,
        state: &State,
        results: &SearchResults,
        hits: &[&MessageHit],
        rows: &mut Rows,
    ) {
        if let Some(only) = &self.only {
            let name = results
                .per_conv
                .iter()
                .find(|c| &c.conv == only)
                .map_or("", |c| c.name.as_str());
            let back = ui
                .horizontal_wrapped(|ui| {
                    ui.add_space(space::L);
                    ui.label(tf("search.in_one", &[("name", name)]));
                    Button::secondary(t("search.in_all")).show(ui).clicked()
                })
                .inner;
            if back {
                rows.picked = Some(SearchPick::Narrow(None));
            }
        }
        if hits.is_empty() {
            return;
        }
        header(ui, t("search.messages"), hits.len(), None);
        for group in grouped(hits) {
            let conv = &group[0].conv;
            // Of files, only those listed are counted.
            let count = results
                .per_conv
                .iter()
                .find(|c| &c.conv == conv)
                .filter(|_| !self.files)
                .map_or(group.len(), |c| c.count);
            let text = tf(
                "search.in_count",
                &[("name", &group[0].conv_name), ("n", &count.to_string())],
            );
            if self.only.is_none() {
                let id = ui.scope_id().with(("search-place", conv));
                if ListRow::new(id, &text).show(ui).clicked() {
                    rows.picked = Some(SearchPick::Narrow(Some(conv.clone())));
                }
            }
            for hit in group {
                self.messages
                    .push((hit.conv.clone(), hit.msg.clone(), hit.ts));
                let selected = rows.add(SearchPick::Conv {
                    conv: hit.conv.clone(),
                    msg: Some(hit.msg.clone()),
                });
                let (rect, clicked) = message_row(ui, state, hit, selected);
                rows.drawn(ui, rect, clicked);
            }
        }
    }

    /// How many messages there are, under them. Returns whether it is on screen with more to
    /// show.
    fn count_line(&self, ui: &mut Ui, results: &SearchResults, shown: usize, told: &Told) -> bool {
        // The type of a file is not in the counts, so the Files tab only knows what it lists.
        let counted = results.per_conv.iter();
        let total: usize = counted
            .filter(|c| self.only.as_ref().is_none_or(|only| only == &c.conv))
            .map(|c| c.count)
            .sum();
        let total = if self.files { shown } else { total.max(shown) };
        let more = told.scope.is_some_and(|s| s.more);
        let left = more || shown < total;
        let key = match (left, told.capped, more) {
            (false, _, _) => "find.count",
            (true, true, _) => "find.count_capped",
            (true, false, true) => "find.count_least",
            (true, false, false) => "find.count_some",
        };
        let at_end = left && !told.capped;
        let (shown, total) = (shown.to_string(), total.to_string());
        let top = ui.cursor().top();
        line(ui, &tf(key, &[("shown", &shown), ("n", &total)]));
        let drawn = Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
        at_end && ui.is_rect_visible(drawn)
    }

    /// Remembers which message was opened.
    fn note(&mut self, pick: &SearchPick) {
        if let SearchPick::Conv {
            conv,
            msg: Some(msg),
        } = pick
        {
            self.opened = self
                .messages
                .iter()
                .position(|(c, m, _)| c == conv && m == msg);
        }
    }

    /// The message result `by` places from the one opened last, staying at the ends.
    pub fn step(&mut self, by: i32, state: &State) -> Option<SearchPick> {
        // What is gone or hidden since the last draw is not stepped to.
        let opened = self.opened.and_then(|at| self.messages.get(at).cloned());
        self.messages
            .retain(|(conv, msg, ts)| !state.is_hidden(conv) && !state.is_unlisted(conv, msg, *ts));
        self.opened = opened.and_then(|o| self.messages.iter().position(|m| *m == o));
        let last = self.messages.len().checked_sub(1)?;
        let next = match self.opened {
            Some(at) if by < 0 => at.saturating_sub(1),
            Some(at) => (at + 1).min(last),
            None => 0,
        };
        self.opened = Some(next);
        let (conv, msg, _) = self.messages.get(next)?.clone();
        // The keys follow.
        self.selected = self
            .rows
            .iter()
            .position(|p| matches!(p, SearchPick::Conv { msg: Some(m), .. } if *m == msg));
        self.reveal = true;
        Some(SearchPick::Conv {
            conv,
            msg: Some(msg),
        })
    }

    /// A new query: the keys start again.
    pub fn restart(&mut self) {
        self.selected = None;
        self.opened = None;
    }

    /// "All results" and "Files (n)": the tabs of the original's global search.
    fn tabs(&mut self, ui: &mut Ui, results: &SearchResults) {
        let files = results
            .messages
            .iter()
            .filter(|m| m.file_name.is_some())
            .count();
        let count = tf("search.tab_files", &[("count", &files.to_string())]);
        let both = [(false, t("search.tab_all")), (true, count.as_str())];
        tabs::show(ui, "search-tabs", &both, &mut self.files);
    }
}

fn line(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui);
    ui.horizontal_wrapped(|ui| {
        ui.add_space(space::XL);
        ui.label(egui::RichText::new(text).color(p.text_secondary));
    });
}

/// Nothing found: what was looked for and how far back.
fn empty(ui: &mut Ui, told: &Told) {
    if told.searching {
        EmptyState::new(t("find.searching")).show(ui);
        return;
    }
    let mut detail = tf("find.looked_for", &[("what", &told.asked)]);
    if let Some(scope) = told.scope {
        detail.push(' ');
        match scope.oldest.and_then(time_fmt::local_date) {
            Some(day) => detail.push_str(&tf(
                "find.looked_back",
                &[
                    ("chats", &scope.chats.to_string()),
                    ("date", &day.format("%d/%m/%Y").to_string()),
                ],
            )),
            None => detail.push_str(t("find.looked_loaded")),
        }
    }
    EmptyState::new(t("search.no_results"))
        .detail(&detail)
        .show(ui);
}

/// A section title with its count; `expanded` is `Some` when it can fold. Returns the new
/// state when the toggle was clicked.
fn header(ui: &mut Ui, title: &str, count: usize, expanded: Option<bool>) -> Option<bool> {
    let p = theme::palette(ui);
    let height = if expanded.is_some() {
        input_mode::target(ui.ctx(), HEADER_HEIGHT)
    } else {
        HEADER_HEIGHT
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().text(
        Pos2::new(rect.min.x + 12.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        tf(
            "search.section_count",
            &[("title", title), ("count", &count.to_string())],
        ),
        theme::semibold(text::SMALL),
        p.text_secondary,
    );
    let open = expanded?;
    let label = if open {
        t("search.show_less")
    } else {
        t("search.show_all")
    };
    let hit = Rect::from_min_max(
        Pos2::new(rect.max.x - 90.0, rect.min.y),
        Pos2::new(rect.max.x - 4.0, rect.max.y),
    );
    let response = ui
        .interact(
            hit,
            ui.scope_id().with(("search-toggle", title)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    focus_ring(ui, &response, hit, radius::SMALL, p.primary);
    ui.painter().text(
        Pos2::new(rect.max.x - 12.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        label,
        theme::regular(text::SMALL),
        p.primary,
    );
    response.clicked().then_some(!open)
}

/// `text` as one line with the `ranges` in the accent colour and bold.
pub(crate) fn highlighted(
    text: &str,
    ranges: &[Range<usize>],
    p: &Palette,
    color: Color32,
    size: f32,
) -> LayoutJob {
    let plain = TextFormat {
        font_id: theme::regular(size),
        color,
        valign: egui::Align::Center,
        ..Default::default()
    };
    let hot = TextFormat {
        font_id: theme::semibold(size),
        color: p.primary,
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    // Ranges that are not on char boundaries of `text` are dropped; the rest are cut around the
    // emoji and emoticons of the whole text, so a mark never changes what is a picture.
    let marks: Vec<Range<usize>> = ranges
        .iter()
        .filter(|r| r.start <= r.end && r.end <= text.len())
        .filter(|r| text.is_char_boundary(r.start) && text.is_char_boundary(r.end))
        .cloned()
        .collect();
    crate::emoji_art::append_marked(&mut job, text, &marks, 0.0, &plain, &hot);
    job
}

fn elide(ui: &Ui, mut job: LayoutJob, width: f32) -> std::sync::Arc<egui::Galley> {
    job.wrap = TextWrapping {
        max_width: width.max(20.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

/// A result row, read aloud as `name`; `selected` when the keys are on it.
fn row_frame(ui: &mut Ui, name: &str, selected: bool) -> (Rect, egui::Response) {
    // Two lines of text, as tall as they are now.
    let title = ui.fonts_mut(|f| f.row_height(&theme::regular(text::SUBTITLE)));
    let second = ui.fonts_mut(|f| f.row_height(&theme::regular(text::BODY)));
    let height = (13.0 + title + second + 7.0).max(ROW_HEIGHT);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let p = theme::palette(ui);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let fill = rect.shrink2(vec2(4.0, 2.0));
    if response.hovered() || selected {
        ui.painter()
            .rect_filled(fill, CornerRadius::same(radius::CARD), p.row_hover);
    }
    focus_ring(ui, &response, fill, radius::CARD, p.primary);
    (
        rect,
        response.on_hover_cursor(egui::CursorIcon::PointingHand),
    )
}

fn name_pick(hit: &NameHit) -> Option<SearchPick> {
    match (&hit.conv, &hit.user) {
        (Some(conv), _) => Some(SearchPick::Conv {
            conv: conv.clone(),
            msg: None,
        }),
        (None, Some(user)) => Some(SearchPick::Person {
            user: user.clone(),
            name: hit.name.clone(),
            avatar: hit.avatar_url.clone(),
        }),
        (None, None) => None,
    }
}

/// Draws a person or group; returns where, and whether it was clicked.
fn name_row(ui: &mut Ui, state: &State, hit: &NameHit, selected: bool) -> (Rect, bool) {
    let (rect, response) = row_frame(ui, &hit.name, selected);
    if !ui.is_rect_visible(rect) {
        return (rect, false);
    }
    let p = theme::palette(ui);
    let center = Pos2::new(rect.min.x + 12.0 + AVATAR / 2.0, rect.center().y);
    match hit.conv.as_ref().and_then(|c| state.conversation(c)) {
        Some(c) => Avatar::conversation(c).paint(ui, state, center, AVATAR),
        None => Avatar::new(&hit.name, &hit.name)
            .url(hit.avatar_url.as_deref())
            .paint(ui, state, center, AVATAR),
    }
    let left = center.x + AVATAR / 2.0 + 12.0;
    let galley = elide(
        ui,
        highlighted(&hit.name, &hit.ranges, p, p.text, 15.0),
        rect.max.x - left - 12.0,
    );
    let at = Pos2::new(left, rect.center().y - galley.size().y / 2.0);
    crate::emoji_art::paint_galley(ui.painter(), at, &galley, p.text);
    (rect, response.clicked())
}

/// Draws a message under its chat's line: who sent it, when, and the piece that matched.
fn message_row(ui: &mut Ui, state: &State, hit: &MessageHit, selected: bool) -> (Rect, bool) {
    let name = format!("{}, {}", hit.conv_name, hit.snippet);
    let (rect, response) = row_frame(ui, &name, selected);
    if !ui.is_rect_visible(rect) {
        return (rect, false);
    }
    let p = theme::palette(ui);
    let center = Pos2::new(rect.min.x + 12.0 + AVATAR / 2.0, rect.center().y);
    let sender = state.display_name(&hit.sender);
    Avatar::new(sender, hit.sender.as_str())
        .url(
            state
                .profile(&hit.sender)
                .and_then(|p| p.avatar_url.as_deref()),
        )
        .paint(ui, state, center, AVATAR);
    let left = center.x + AVATAR / 2.0 + 12.0;
    let mut when = time_fmt::list_time_relative(hit.ts, time_fmt::now());
    if state.is_unencrypted(&hit.msg) {
        when = format!("{} \u{b7} {when}", crate::i18n::t("e2ee.plain_mark"));
    }
    let when = ui
        .painter()
        .layout_no_wrap(when, theme::regular(text::CAPTION), p.text_secondary);
    let right = rect.max.x - 12.0;
    ui.painter().galley(
        Pos2::new(right - when.size().x, rect.min.y + 12.0),
        when.clone(),
        Color32::PLACEHOLDER,
    );
    let who = if hit.outgoing {
        t("search.you")
    } else {
        hit.sender_name.as_str()
    };
    let title = elide(
        ui,
        highlighted(who, &[], p, p.text, 15.0),
        right - when.size().x - 8.0 - left,
    );
    crate::emoji_art::paint_galley(
        ui.painter(),
        Pos2::new(left, rect.min.y + 11.0),
        &title,
        p.text,
    );
    let mut line = hit.snippet.clone();
    let mut ranges = hit.ranges.clone();
    // A message found by the filters alone may have no words.
    if line.is_empty() {
        t("find.no_words").clone_into(&mut line);
    }
    // A place is told from words that happen to name one.
    if hit.place {
        let pin = format!("{} ", crate::icons::MAP_PIN);
        line.insert_str(0, &pin);
        for r in &mut ranges {
            *r = r.start + pin.len()..r.end + pin.len();
        }
    }
    let snippet = elide(
        ui,
        highlighted(&line, &ranges, p, p.text_secondary, 14.0),
        right - left,
    );
    crate::emoji_art::paint_galley(
        ui.painter(),
        Pos2::new(left, rect.min.y + 13.0 + title.size().y),
        &snippet,
        p.text_secondary,
    );
    (rect, response.clicked())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::search::search;
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, MessageBody,
        Reactions, Timestamp, UserId,
    };

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn highlight_ranges_are_byte_offsets_around_emoji() {
        let p = &theme::LIGHT;
        // Byte ranges of the source text; the emoji and the emoticon stay whole pictures.
        let text = "xin 😀 chào :) bạn";
        let at = text.find("chào").unwrap();
        let job = highlighted(text, &[at..at + "chào :)".len()], p, Color32::BLACK, 14.0);
        assert_eq!(crate::emoji_art::decode(&job.text).text, text);
        let hot: String = job
            .sections
            .iter()
            .filter(|s| s.format.color == p.primary)
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert!(hot.starts_with("chào"), "{hot:?}");
        // A range that cuts a character in two is ignored, not a panic.
        let bad = text.find('😀').unwrap() + 1;
        let job = highlighted(text, &[bad..bad + 2], p, Color32::BLACK, 14.0);
        assert_eq!(crate::emoji_art::decode(&job.text).text, text);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn highlight_splits_the_text_at_the_ranges() {
        let ctx = egui::Context::default();
        let p = theme::palette_of(false);
        let _ = &ctx;
        let text = "Tiếng Việt hay";
        let at = text.find("Việt").unwrap();
        let job = highlighted(text, &[at..at + "Việt".len()], p, Color32::BLACK, 14.0);
        assert_eq!(job.text, "Tiếng Việt hay");
        assert_eq!(job.sections.len(), 3);
        assert_eq!(job.sections[1].format.color, p.primary);
        assert_eq!(job.sections[0].format.color, Color32::BLACK);
    }

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("a"),
                ConversationKind::Direct {
                    peer: UserId::new("a"),
                },
                "Nguyễn Văn An",
            ),
            Conversation::new(
                ConvId::new("g"),
                ConversationKind::Group { member_count: 4 },
                "Nhóm An Phát",
            ),
        ]));
        s.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("g"),
            messages: vec![IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("a"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Text("Ăn tối ở An Phát nhé".into()),
                reactions: Reactions::default(),
            }],
            has_older: false,
        });
        s
    }

    #[test]
    fn results_draw_headless_in_both_themes() {
        let s = state();
        let results = search(&s, "an");
        assert_eq!(results.contacts.len(), 1);
        assert_eq!(results.groups.len(), 1);
        assert_eq!(results.messages.len(), 1);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut panel = SearchPanel::default();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(
                    panel.show(ui, &s, &results, &Told::default(), Keys::default()),
                    None
                );
            });
            out.textures_delta.clear();
        }
        // An empty result set draws the notice.
        let empty = search(&s, "zzzz");
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(
                panel.show(ui, &s, &empty, &Told::default(), Keys::default()),
                None
            );
        });
        out.textures_delta.clear();
    }

    #[test]
    fn the_keys_go_through_the_results_and_f3_goes_on_from_the_one_opened() {
        let s = state();
        let results = search(&s, "an");
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut panel = SearchPanel::default();
        let frame = |panel: &mut SearchPanel, keys| {
            let mut picked = None;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                picked = panel.show(ui, &s, &results, &Told::default(), keys);
            });
            out.textures_delta.clear();
            picked
        };
        assert_eq!(frame(&mut panel, Keys::default()), None);
        let down = Keys {
            down: true,
            ..Keys::default()
        };
        // The contact, the group, then the message.
        for _ in 0..3 {
            assert_eq!(frame(&mut panel, down), None);
        }
        let enter = Keys {
            enter: true,
            ..Keys::default()
        };
        let message = Some(SearchPick::Conv {
            conv: ConvId::new("g"),
            msg: Some(MsgId::new("m1")),
        });
        assert_eq!(frame(&mut panel, enter), message);
        assert!(
            panel.step(1, &State::new()) == message,
            "one hit: it stays there"
        );
        assert_eq!(panel.step(-1, &State::new()), message);
    }
}
