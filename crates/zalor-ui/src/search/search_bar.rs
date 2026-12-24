//! Search inside a chat: the bar under the header and the navigation over the matches.
//!
//! Zalo has no server-side message search call (`docs/re/message-actions.md` §5), so this
//! searches the messages the model has: the loaded window, which grows as older history is
//! paged in from the server or the synced store. Up goes to the next older match, loading older
//! history when the loaded ones run out.

use egui::{Align, Layout, RichText, Ui};
use zalor_model::search_filter::Filter;
use zalor_model::{ConvId, HistoryTarget, MsgId, State};

use crate::search_filter_ui::{Chips, FilterRow};

use crate::components::icon_button::IconButton;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::keyboard::Kind;
use crate::log_extras::{Highlight, icons};
use crate::theme;
use crate::tokens::space;

/// The longest keyword (`search_message.in_chat.max_kw_len`, compact-app-pc @4555669; the
/// field's `maxLength` @11785000).
pub const MAX_KEYWORD: usize = 100;

/// Narrower than this, the match count goes under the field.
const NARROW_BAR: f32 = 480.0;

/// Pages of older history the search loads by itself looking for a first match.
pub const AUTO_PAGES: u32 = 20;

/// What the navigation asks the screen to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Move {
    /// Scroll to this message.
    Jump(u64),
    /// Load an older page of history, then look again.
    LoadOlder,
    /// Load the stored history back to this match, then look again.
    LoadUntil(MsgId),
    /// Look through all of the stored history.
    SearchStored(String, Filter),
    /// Ask for a day to scroll to.
    PickDate,
}

/// The matches (oldest first) and which one the search is on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchNav {
    hits: Vec<u64>,
    current: Option<usize>,
    /// Older history was asked for to find a match before the current one.
    waiting: bool,
    /// Pages loaded on its own so far.
    pages: u32,
    /// Matches in the stored history that are older than what is loaded, and the newest of them.
    stored: usize,
    next_stored: Option<MsgId>,
}

impl SearchNav {
    /// The message the search is on.
    pub fn current_uid(&self) -> Option<u64> {
        self.current.and_then(|i| self.hits.get(i)).copied()
    }

    /// "3 / 12": the position of the current match among all.
    pub fn position(&self) -> Option<(usize, usize)> {
        self.current
            .map(|i| (self.stored + i + 1, self.stored + self.hits.len()))
    }

    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    /// What the stored history holds before the loaded messages: how many matches, and the
    /// newest of them.
    pub fn set_stored(&mut self, matches: usize, newest: Option<MsgId>) {
        self.stored = matches;
        self.next_stored = newest;
    }

    /// Whether older history was asked for and has not arrived.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// A new query: starts at the newest match.
    pub fn restart(&mut self, hits: Vec<u64>, has_older: bool) -> Option<Move> {
        self.hits = hits;
        self.waiting = false;
        self.pages = 0;
        self.current = self.hits.len().checked_sub(1);
        match self.current_uid() {
            Some(uid) => Some(Move::Jump(uid)),
            None => self.page_more(has_older),
        }
    }

    /// The messages changed (history arrived, a message came in): the matches again, staying on
    /// the current message when it is still a match. A wait for older matches ends with the first
    /// older one.
    pub fn update(&mut self, hits: Vec<u64>, has_older: bool) -> Option<Move> {
        let before = self.current_uid();
        let was_empty = self.hits.is_empty();
        let index = before.and_then(|uid| hits.iter().position(|h| *h == uid));
        let old_index = self.current;
        self.hits = hits;
        if self.hits.is_empty() {
            self.current = None;
            return self.page_more(has_older);
        }
        if let Some(i) = index
            && self.waiting
            && i > 0
        {
            self.waiting = false;
            self.current = Some(i - 1);
            return Some(Move::Jump(self.hits[i - 1]));
        }
        self.current = match index {
            Some(i) => Some(i),
            // The current match is gone (deleted) or there was none: stay near it, or start at
            // the newest.
            None => Some(old_index.map_or(self.hits.len() - 1, |i| i.min(self.hits.len() - 1))),
        };
        if self.waiting {
            return self.page_more(has_older);
        }
        let uid = self.current_uid()?;
        (was_empty || Some(uid) != before).then_some(Move::Jump(uid))
    }

    /// Asks for another page of older history, up to [`AUTO_PAGES`] in a row; ends a wait when
    /// there is none to ask for.
    fn page_more(&mut self, has_older: bool) -> Option<Move> {
        // A stored match is loaded in one step, however far back it is.
        if let Some(id) = &self.next_stored {
            Some(Move::LoadUntil(id.clone()))
        } else if has_older && self.pages < AUTO_PAGES {
            self.pages += 1;
            Some(Move::LoadOlder)
        } else {
            self.waiting = false;
            None
        }
    }

    /// The next older match (Up). At the oldest loaded one it asks for older history.
    pub fn older(&mut self, has_older: bool) -> Option<Move> {
        match self.current {
            Some(i) if i > 0 => {
                self.current = Some(i - 1);
                self.current_uid().map(Move::Jump)
            }
            Some(_) if has_older || self.next_stored.is_some() => {
                self.waiting = true;
                self.pages = 0;
                self.page_more(has_older)
            }
            Some(_) => None,
            None => {
                self.current = self.hits.len().checked_sub(1);
                self.current_uid().map(Move::Jump)
            }
        }
    }

    /// The next newer match (Down).
    pub fn newer(&mut self) -> Option<Move> {
        match self.current {
            Some(i) if i + 1 < self.hits.len() => {
                self.current = Some(i + 1);
                self.current_uid().map(Move::Jump)
            }
            Some(_) => None,
            None => {
                self.current = (!self.hits.is_empty()).then_some(0);
                self.current_uid().map(Move::Jump)
            }
        }
    }
}

/// The search bar's state for the open conversation.
#[derive(Default)]
pub struct SearchBar {
    open: bool,
    conv: Option<ConvId>,
    query: String,
    /// What the matches were computed for: the query, the window's revision, the filter and the
    /// answers about the stored history.
    computed: Option<(String, u64, Filter, u64)>,
    nav: SearchNav,
    /// The stored match being loaded, and those that turned out not to be there.
    wanted: Option<MsgId>,
    missing: Vec<MsgId>,
    focus: bool,
    /// The sender and date filters, and the row that edits them.
    filter: Filter,
    filter_row: FilterRow,
}

impl SearchBar {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.focus = true;
        } else {
            self.close();
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.computed = None;
        self.nav = SearchNav::default();
        self.filter = Filter::default();
    }

    /// What the log highlights while the bar is open.
    pub fn highlight(&self) -> Option<Highlight> {
        (self.open && !self.query.trim().is_empty()).then(|| Highlight {
            query: self.query.clone(),
            current: self.nav.current_uid(),
        })
    }

    /// Searches again when the query or the messages changed. Returns what to do about it.
    fn refresh(&mut self, state: &State, conv: &ConvId) -> Vec<Move> {
        if self.conv.as_ref() != Some(conv) {
            // Another conversation: the search ends.
            self.close();
            self.conv = Some(conv.clone());
            return Vec::new();
        }
        let Some(window) = state.messages(conv) else {
            return Vec::new();
        };
        let has_older = window.has_older() && !window.is_loading_older();
        let key = (
            self.query.trim().to_owned(),
            window.rev(),
            self.filter.clone(),
            state.history_answers(),
        );
        if self.computed.as_ref() == Some(&key) {
            // Idle: nothing changed, but an unfinished wait for older history goes on once the
            // page in flight has arrived.
            return Vec::new();
        }
        let same_query = self
            .computed
            .as_ref()
            .is_some_and(|(q, _, f, _)| *q == key.0 && *f == key.2);
        self.computed = Some(key);
        if self.query.trim().is_empty() {
            self.nav = SearchNav::default();
            return Vec::new();
        }
        let query = self.query.trim().to_owned();
        if !same_query {
            self.missing.clear();
            self.wanted = None;
        }
        // Asking again for one that is gone would never end.
        if let Some(id) = self.wanted.take_if(|id| {
            state.history_located(conv, &HistoryTarget::Message(id.clone())) == Some(None)
        }) {
            self.missing.push(id);
        }
        let oldest = window.iter().next().map(|m| m.ts);
        let older: Vec<&MsgId> = state
            .history_hits(conv, &query, &self.filter)
            .iter()
            .filter(|(id, ts)| {
                oldest.is_some_and(|oldest| *ts <= oldest)
                    && window.by_server_id(id).is_none()
                    && !self.missing.contains(id)
            })
            .map(|(id, _)| id)
            .collect();
        self.nav
            .set_stored(older.len(), older.last().map(|id| (*id).clone()));
        let hits: Vec<u64> = state
            .search_filtered(conv, &self.query, &self.filter)
            .into_iter()
            .map(|h| h.uid)
            .collect();
        let mut moves = Vec::new();
        let step = if same_query {
            self.nav.update(hits, has_older)
        } else {
            moves.push(Move::SearchStored(query, self.filter.clone()));
            self.nav.restart(hits, has_older)
        };
        moves.extend(step);
        moves
    }

    /// The "Filter:" row under the field: sender (not in a chat with yourself) and date.
    fn show_filters(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) {
        let me = state.account().map(|a| a.user_id.clone());
        let own_chat = state.conversation(conv).is_some_and(|c| {
            matches!(&c.kind, zalor_model::ConversationKind::Direct { peer } if Some(peer) == me.as_ref())
        });
        let mut senders = state.messages(conv).map_or_else(Vec::new, |w| {
            crate::search_filter_ui::senders_of(w.iter().map(|m| &m.sender), me.as_ref(), |id| {
                state.display_name(id).to_owned()
            })
        });
        if state.community_restricted(conv) {
            senders.retain(|(id, _)| Some(id) == me.as_ref() || state.role_of(conv, id).is_admin());
        }
        if own_chat {
            self.filter.sender = None;
            self.filter.mention = None;
        } else if let Some(me) = &me
            && !senders.iter().any(|(id, _)| id == me)
        {
            senders.insert(0, (me.clone(), t("search.you").to_owned()));
        }
        let chips = if own_chat { Chips::None } else { Chips::Sender };
        self.filter_row.date_jump = true;
        self.filter_row.show(ui, &mut self.filter, chips, &senders);
    }

    /// Shows the bar (when open) and returns what the screen should do.
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<Move> {
        let mut moves = Vec::new();
        if !self.open {
            self.conv = Some(conv.clone());
            return moves;
        }
        moves.extend(self.refresh(state, conv));
        let p = theme::palette(ui);
        let has_older = state
            .messages(conv)
            .is_some_and(|w| w.has_older() && !w.is_loading_older());
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let shift = ui.input(|i| i.modifiers.shift);
        let escape = ui.input(crate::app::plain_escape);
        // Too narrow for the count beside the field: it goes on its own line.
        let narrow = ui.available_width() < NARROW_BAR;
        let mut below = None;
        ui.horizontal(|ui| {
            ui.add_space(space::XL);
            // Right to left: the buttons and the count first, the field takes what is left.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(space::L);
                let button = |ui: &mut Ui, glyph, hint, enabled| {
                    IconButton::new(glyph, hint)
                        .size(28.0)
                        .enabled(enabled)
                        .show(ui)
                        .clicked()
                };
                if button(ui, crate::icons::X, t("chat.search_close"), true) {
                    self.close();
                }
                let can = !self.nav.is_empty();
                if button(ui, crate::icons::CARET_DOWN, t("chat.search_next"), can) {
                    moves.extend(self.nav.newer());
                }
                let older = can || has_older;
                if button(ui, icons::CARET_UP, t("chat.search_previous"), older) {
                    moves.extend(self.nav.older(has_older));
                }
                let status = if self.query.trim().is_empty() {
                    String::new()
                } else if let Some((at, total)) = self.nav.position() {
                    tf(
                        "chat.search_position",
                        &[("current", &at.to_string()), ("total", &total.to_string())],
                    )
                } else if self.nav.is_waiting() || has_older {
                    t("chat.search_loading").to_owned()
                } else {
                    t("common.no_matches").to_owned()
                };
                let status = RichText::new(status).color(p.text_secondary);
                if narrow {
                    below = Some(status);
                } else {
                    ui.label(status);
                }
                let edit = TextField::new("chat-search-field", &mut self.query)
                    .icon(crate::icons::MAGNIFYING_GLASS)
                    .hint(t("chat.search_hint"))
                    .char_limit(MAX_KEYWORD)
                    .kind(Kind::Search)
                    .show(ui);
                if self.focus {
                    edit.request_focus();
                    self.focus = false;
                }
                if edit.lost_focus() && enter {
                    moves.extend(if shift {
                        self.nav.newer()
                    } else {
                        self.nav.older(has_older)
                    });
                    edit.request_focus();
                }
            });
        });
        if let Some(id) = moves.iter().rev().find_map(|m| match m {
            Move::LoadUntil(id) => Some(id),
            _ => None,
        }) {
            self.wanted = Some(id.clone());
        }
        if let Some(status) = below.filter(|_| !self.query.trim().is_empty()) {
            ui.horizontal(|ui| {
                ui.add_space(space::XL);
                ui.label(status);
            });
        }
        self.show_filters(ui, state, conv);
        if std::mem::take(&mut self.filter_row.date_jump_asked) {
            moves.push(Move::PickDate);
        }
        if escape {
            self.close();
        }
        moves
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_query_starts_at_the_newest_match_and_up_goes_older() {
        let mut nav = SearchNav::default();
        assert_eq!(nav.restart(vec![3, 7, 9], false), Some(Move::Jump(9)));
        assert_eq!(nav.position(), Some((3, 3)));
        assert_eq!(nav.older(false), Some(Move::Jump(7)));
        assert_eq!(nav.older(false), Some(Move::Jump(3)));
        // The oldest and nothing older on the server: stays.
        assert_eq!(nav.older(false), None);
        assert_eq!(nav.position(), Some((1, 3)));
        assert_eq!(nav.newer(), Some(Move::Jump(7)));
        assert_eq!(nav.newer(), Some(Move::Jump(9)));
        assert_eq!(nav.newer(), None);
    }

    #[test]
    fn going_past_the_oldest_match_loads_history_and_lands_on_the_next_older_one() {
        let mut nav = SearchNav::default();
        nav.restart(vec![5, 8], true);
        assert_eq!(nav.older(true), Some(Move::Jump(5)));
        assert_eq!(nav.older(true), Some(Move::LoadOlder));
        assert!(nav.is_waiting());
        // The page had no match: still waiting, keeps paging.
        assert_eq!(nav.update(vec![5, 8], true), Some(Move::LoadOlder));
        // The next page has two.
        assert_eq!(nav.update(vec![1, 2, 5, 8], true), Some(Move::Jump(2)));
        assert!(!nav.is_waiting());
        assert_eq!(nav.position(), Some((2, 4)));
    }

    #[test]
    fn the_wait_ends_when_history_runs_out() {
        let mut nav = SearchNav::default();
        nav.restart(vec![5], true);
        assert_eq!(nav.older(true), Some(Move::LoadOlder));
        // The last page had nothing and there is no more.
        assert_eq!(nav.update(vec![5], false), None);
        assert!(!nav.is_waiting());
        assert_eq!(nav.current_uid(), Some(5));
    }

    #[test]
    fn no_match_pages_back_on_its_own_up_to_the_cap() {
        let mut nav = SearchNav::default();
        assert_eq!(nav.restart(vec![], true), Some(Move::LoadOlder));
        for _ in 1..AUTO_PAGES {
            assert_eq!(nav.update(vec![], true), Some(Move::LoadOlder));
        }
        assert_eq!(nav.update(vec![], true), None);
        // A match turns up in a later page: the search jumps to it.
        let mut nav = SearchNav::default();
        nav.restart(vec![], true);
        assert_eq!(nav.update(vec![4], true), Some(Move::Jump(4)));
        // No match and no history: nothing to do.
        let mut nav = SearchNav::default();
        assert_eq!(nav.restart(vec![], false), None);
        assert_eq!(nav.position(), None);
    }

    #[test]
    fn new_messages_keep_the_current_match() {
        let mut nav = SearchNav::default();
        nav.restart(vec![2, 4], false);
        nav.older(false);
        assert_eq!(nav.current_uid(), Some(2));
        // A newer match arrives: the position stays on message 2.
        assert_eq!(nav.update(vec![2, 4, 9], false), None);
        assert_eq!(nav.current_uid(), Some(2));
        assert_eq!(nav.position(), Some((1, 3)));
    }
}
