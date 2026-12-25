//! The global search results: contacts, groups and messages, with the matched words
//! highlighted (`docs/re/chat-list-actions.md` §9). Replaces the chat list while the search
//! field has text.

use crate::components::scroll::finger_scroll;
use std::ops::Range;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Color32, CornerRadius, Pos2, Rect, Role, ScrollArea, Sense, TextFormat, Ui, WidgetInfo, vec2,
};
use zalor_model::search::{MessageHit, NameHit, SearchResults};
use zalor_model::{ConvId, MsgId, State, UserId};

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

/// Which sections the user expanded.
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
    /// "Search in" shows every conversation.
    places_open: bool,
}

impl SearchPanel {
    /// Draws the results. Returns the result clicked.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &State,
        results: &SearchResults,
    ) -> Option<SearchPick> {
        self.tabs(ui, results);
        if self.files {
            return Self::show_files(ui, state, results);
        }
        if results.is_empty() && self.only.is_none() {
            EmptyState::new(t("search.no_results")).show(ui);
            return None;
        }
        let mut picked = None;
        let scrolled = ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("zalor-search-results")
            .show(ui, |ui| {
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
                        if let Some(pick) = name_row(ui, state, hit) {
                            picked = Some(pick);
                        }
                    }
                }
                if let Some(pick) = self.places(ui, results) {
                    picked = Some(pick);
                }
                if !results.messages.is_empty() {
                    header(ui, t("search.messages"), results.messages.len(), None);
                    for hit in &results.messages {
                        if message_row(ui, state, hit) {
                            picked = Some(SearchPick::Conv {
                                conv: hit.conv.clone(),
                                msg: Some(hit.msg.clone()),
                            });
                        }
                    }
                }
            });
        finger_scroll(ui, &scrolled);
        picked
    }
}

impl SearchPanel {
    /// "Search in": how many messages matched per conversation; a click narrows to it.
    fn places(&mut self, ui: &mut Ui, results: &SearchResults) -> Option<SearchPick> {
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
            return back.then_some(SearchPick::Narrow(None));
        }
        if results.per_conv.len() < 2 {
            return None;
        }
        let more = results.per_conv.len() > COLLAPSED;
        if let Some(toggle) = header(
            ui,
            t("search.in"),
            results.per_conv.len(),
            more.then_some(self.places_open),
        ) {
            self.places_open = toggle;
        }
        let shown = if self.places_open {
            results.per_conv.len()
        } else {
            COLLAPSED
        };
        let mut picked = None;
        for place in results.per_conv.iter().take(shown) {
            let text = tf(
                "search.in_count",
                &[("name", &place.name), ("n", &place.count.to_string())],
            );
            let id = ui.scope_id().with(("search-place", &place.conv));
            if ListRow::new(id, &text).show(ui).clicked() {
                picked = Some(SearchPick::Narrow(Some(place.conv.clone())));
            }
        }
        picked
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

    fn show_files(ui: &mut Ui, state: &State, results: &SearchResults) -> Option<SearchPick> {
        let hits: Vec<&MessageHit> = results
            .messages
            .iter()
            .filter(|m| m.file_name.is_some())
            .collect();
        if hits.is_empty() {
            EmptyState::new(t("search.no_results")).show(ui);
            return None;
        }
        let mut picked = None;
        let scrolled = ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("zalor-search-files")
            .show(ui, |ui| {
                for hit in hits {
                    if message_row(ui, state, hit) {
                        picked = Some(SearchPick::Conv {
                            conv: hit.conv.clone(),
                            msg: Some(hit.msg.clone()),
                        });
                    }
                }
            });
        finger_scroll(ui, &scrolled);
        picked
    }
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

/// A result row, read aloud as `name`.
fn row_frame(ui: &mut Ui, name: &str) -> (Rect, egui::Response) {
    // Two lines of text, as tall as they are now.
    let title = ui.fonts_mut(|f| f.row_height(&theme::regular(text::SUBTITLE)));
    let second = ui.fonts_mut(|f| f.row_height(&theme::regular(text::BODY)));
    let height = (13.0 + title + second + 7.0).max(ROW_HEIGHT);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let p = theme::palette(ui);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let fill = rect.shrink2(vec2(4.0, 2.0));
    if response.hovered() {
        ui.painter()
            .rect_filled(fill, CornerRadius::same(radius::CARD), p.row_hover);
    }
    focus_ring(ui, &response, fill, radius::CARD, p.primary);
    (
        rect,
        response.on_hover_cursor(egui::CursorIcon::PointingHand),
    )
}

fn name_row(ui: &mut Ui, state: &State, hit: &NameHit) -> Option<SearchPick> {
    let (rect, response) = row_frame(ui, &hit.name);
    if !ui.is_rect_visible(rect) {
        return None;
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
    if !response.clicked() {
        return None;
    }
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

fn message_row(ui: &mut Ui, state: &State, hit: &MessageHit) -> bool {
    let (rect, response) = row_frame(ui, &format!("{}, {}", hit.conv_name, hit.snippet));
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let p = theme::palette(ui);
    let center = Pos2::new(rect.min.x + 12.0 + AVATAR / 2.0, rect.center().y);
    match state.conversation(&hit.conv) {
        Some(c) => Avatar::conversation(c).paint(ui, state, center, AVATAR),
        None => Avatar::new(&hit.conv_name, hit.conv.as_str()).paint(ui, state, center, AVATAR),
    }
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
    let title = elide(
        ui,
        highlighted(&hit.conv_name, &[], p, p.text, 15.0),
        right - when.size().x - 8.0 - left,
    );
    crate::emoji_art::paint_galley(
        ui.painter(),
        Pos2::new(left, rect.min.y + 11.0),
        &title,
        p.text,
    );
    let who = if hit.outgoing {
        t("search.you").to_owned()
    } else {
        hit.sender_name.clone()
    };
    let prefix = format!("{who}: ");
    let shift = prefix.len();
    let ranges: Vec<Range<usize>> = hit
        .ranges
        .iter()
        .map(|r| r.start + shift..r.end + shift)
        .collect();
    let mut line = format!("{prefix}{}", hit.snippet);
    // A place is told from words that happen to name one.
    let mut ranges = ranges;
    if hit.place {
        let pin = format!("{} ", crate::icons::MAP_PIN);
        line.insert_str(prefix.len(), &pin);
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
    response.clicked()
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
                assert_eq!(panel.show(ui, &s, &results), None);
            });
            out.textures_delta.clear();
        }
        // An empty result set draws the notice.
        let empty = search(&s, "zzzz");
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(panel.show(ui, &s, &empty), None);
        });
        out.textures_delta.clear();
    }
}
