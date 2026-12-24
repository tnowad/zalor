//! The chat list: search, avatar, name, last message, time and unread badge
//! (docs/ui-reference.md §3).

use crate::i18n::{t, tf};
use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Galley, Pos2, Rect, ScrollArea, Sense,
    TextFormat, Ui, vec2,
};
use zalor_model::search::search_filtered;
use zalor_model::{
    ChatTab, Command, ConvId, Conversation, ListEntry, MsgId, SendState, State, Timestamp,
};

use crate::chat_list_menu::{self, LabelManager, ListIntent, MenuOutput};
use crate::model::ModelCore;
use crate::search_panel::{SearchPanel, SearchPick};
use crate::theme::{self, Palette};
use crate::{icons, time_fmt};

/// Row pitch: the 70 px selection fill plus a 4 px gap above and below.
const ROW_HEIGHT: f32 = 78.0;
const AVATAR: f32 = 48.0;
/// Horizontal inset of the selection / hover fill.
const INSET: f32 = 8.0;
/// Vertical inset of the selection / hover fill.
const INSET_Y: f32 = 4.0;
/// Right padding inside the fill.
const PAD_RIGHT: f32 = 8.0;

/// Where the parts of a row sit, from the row's full rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowGeometry {
    fill: Rect,
    avatar_center: Pos2,
    text_left: f32,
    right: f32,
    /// Vertical centre of the name / time line and of the preview / badge line.
    line1: f32,
    line2: f32,
}

fn row_geometry(rect: Rect) -> RowGeometry {
    let fill = rect.shrink2(vec2(INSET, INSET_Y));
    let avatar_center = Pos2::new(fill.min.x + 8.0 + AVATAR / 2.0, fill.center().y);
    RowGeometry {
        fill,
        avatar_center,
        text_left: avatar_center.x + AVATAR / 2.0 + 13.0,
        right: fill.max.x - PAD_RIGHT,
        line1: fill.min.y + 25.0,
        line2: fill.min.y + 50.0,
    }
}
const SEARCH_HEIGHT: f32 = 32.0;
/// The margin of the list's frame in `app.rs` (`list_frame`). The list bleeds over it so its
/// rows and dividers run edge to edge like the reference; set both to 0 if that margin goes.
const FRAME_MARGIN: egui::Vec2 = vec2(8.0, 12.0);
/// Inset of the header's controls (search, tabs) from the list's edges.
const HEADER_INSET: f32 = 16.0;
/// Space above the search field: the reference puts it 16 px from the top.
const HEADER_TOP: f32 = 16.0;
/// The reference's search-field fill (light theme).
const SEARCH_FILL: Color32 = Color32::from_rgb(0xf1, 0xf2, 0xf4);

const TAB_HEIGHT: f32 = 32.0;

/// The people the global search's sender chip offers for a query and model revision.
type SenderCache = ((String, u64), Vec<(zalor_model::UserId, String)>);

#[derive(Default)]
#[allow(clippy::struct_excessive_bools, reason = "independent one-frame flags")]
pub struct ChatList {
    search: String,
    tab: ChatTab,
    /// Showing the conversations behind the "Strangers" line.
    strangers: bool,
    /// The "Create group" dialog, while open.
    new_group: Option<crate::new_group::NewGroupDialog>,
    /// The global search results, while the search field has text.
    panel: SearchPanel,
    /// The global search's sender / type and date filters, and the row that edits them.
    search_filter: zalor_model::search_filter::Filter,
    search_filter_row: crate::search_filter_ui::FilterRow,
    senders: Option<SenderCache>,
    /// Only the conversations with this label ("Phân loại" filter).
    filter: Option<i64>,
    /// Only the unread conversations (the dropdown's "Unread"), on top of the label.
    unread_only: bool,
    /// Only the groups that mentioned the account in the last so many days ("Mentions me").
    mention_days: Option<i64>,
    /// The delete confirmation, while open.
    delete: Option<ConvId>,
    /// The "you can pin at most N" dialog.
    pin_limit: crate::pin_limit::PinLimitDialog,
    labels: LabelManager,
    /// The synced-history search asked for the current query.
    stored_for: String,
    /// The last search: its query and the model's change count, and what it found.
    cached: Option<(
        (String, u64, zalor_model::search_filter::Filter),
        zalor_model::search::SearchResults,
    )>,
    /// Put the cursor in the search field on the next frame ([`ChatList::focus_search`]).
    focus_search: bool,
    /// Where the search row was drawn last frame (the banners must stay clear of it).
    header_rect: Option<Rect>,
    /// Mute choices made in a row's right-click menu, until the window takes them.
    mute_requests: Vec<crate::mute::MuteRequest>,
    /// The add-friend button was clicked; the window takes it and opens the Contacts search.
    add_friend: bool,
    /// The search box had the focus this frame, and the "Message filtering" chips under it are
    /// kept until the click that moved the focus is over ([`crate::noti_center`]).
    search_focused: bool,
    chips_held: bool,
    /// The quick contacts, as the settings have them (set by the window each frame).
    pub(crate) favorites: Arc<std::collections::BTreeSet<String>>,
    /// The conversation to mark or unmark, until the window takes it.
    favorite_toggle: Option<ConvId>,
    /// The settings page picked from the search, until the window takes it.
    open_settings: Option<crate::dialogs::Page>,
    /// The number "Find friend via phone number" was clicked for, until the window takes it.
    find_phone: Option<String>,
    /// The chip clicked; the window takes it and opens the notification center.
    noti_open: Option<crate::noti_center::NotiTab>,
    /// The dialogs of the row menu's extras and the hidden-chat PIN.
    dialogs: crate::row_dialogs::RowDialogs,
    /// Several conversations picked for one action.
    select: crate::chat_select::Selection,
    /// Deletions that can still be undone.
    undo: crate::undo_delete::Held,
    /// What the user did this frame; [`ChatList::drive`] hands it to the model.
    out: ListOutput,
}

/// What the list asks of the app: model intents, commands, and a message to scroll to.
#[derive(Default)]
struct ListOutput {
    intents: Vec<ListIntent>,
    commands: Vec<Command>,
    jump: Option<(ConvId, MsgId)>,
    /// A conversation opened from the search results, and one to take off the recent list.
    searched: Option<ConvId>,
    forget: Option<ConvId>,
    /// The keyword of a search whose result was opened, and a change to the history.
    word: Option<String>,
    history: Option<HistoryChange>,
    /// A person found by search with no chat yet: their id, name and picture.
    person: Option<(zalor_model::UserId, String, Option<String>)>,
}

enum HistoryChange {
    Pause(bool),
    Clear,
}

/// What a list line is: a conversation, or the folded strangers.
enum Line<'a> {
    Conv(&'a Conversation),
    Strangers {
        count: usize,
        unread: u32,
        newest: &'a Conversation,
    },
}

impl ChatList {
    /// Shows the list. Returns the conversation the user clicked.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        // Edge to edge over the frame's margin, and no gap between list lines.
        // It starts at the cursor, not the panel's top, so banners drawn above stay clear.
        let area = Rect::from_min_max(
            Pos2::new(ui.max_rect().min.x, ui.cursor().min.y) - vec2(FRAME_MARGIN.x, 0.0),
            ui.max_rect().max + FRAME_MARGIN,
        );
        // A child that claims nothing from the parent, so it cannot make the panel grow.
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        child.spacing_mut().item_spacing.y = 0.0;
        let picked = self.show_inner(&mut child, state);
        // Hold the panel at its own width and height (the bleed is not claimed).
        ui.allocate_space(ui.available_size());
        picked
    }

    /// The search field, then "Add friend" and "Create group" as in Zalo PC's list header,
    /// `inset` px from the column's edges, starting [`HEADER_TOP`] from its top.
    fn header_row(&mut self, ui: &mut Ui, inset: f32) {
        ui.add_space(HEADER_TOP - FRAME_MARGIN.y);
        let row = ui.horizontal(|ui| {
            let spacing = ui.spacing_mut();
            spacing.item_spacing.x = 0.0;
            ui.add_space(inset);
            let width = (ui.available_width() - inset - 6.0 - 2.0 * SEARCH_HEIGHT - 2.0).max(80.0);
            ui.allocate_ui(vec2(width, SEARCH_HEIGHT), |ui| {
                let field = search_field(ui, "zalor-chat-search", &mut self.search);
                self.search_focused = field.has_focus();
                if std::mem::take(&mut self.focus_search) {
                    field.request_focus();
                }
            });
            ui.add_space(6.0);
            // The add-friend flow lives on the Contacts page: the window opens it.
            if crate::widgets::thin_icon_button(
                ui,
                SEARCH_HEIGHT,
                t("chats.add_friend"),
                false,
                &|p, c, color| crate::widgets::thin_glyph(p, c, icons::USER_PLUS, 20.0, color),
            )
            .clicked()
            {
                self.add_friend = true;
            }
            ui.add_space(2.0);
            if crate::widgets::thin_icon_button(
                ui,
                SEARCH_HEIGHT,
                t("chats.create_group"),
                self.new_group.is_some(),
                &|p, c, color| crate::widgets::paint_users_plus(p, c, 20.0, color),
            )
            .clicked()
            {
                self.new_group = Some(crate::new_group::NewGroupDialog::default());
            }
        });
        self.header_rect = Some(row.response.rect);
    }

    /// The header on its own, above the Contacts navigation (which keeps it, as Zalo PC does).
    /// The column's frame supplies [`FRAME_MARGIN`].
    pub fn contacts_header(&mut self, ui: &mut Ui) {
        self.header_row(ui, HEADER_INSET - FRAME_MARGIN.x);
    }

    /// Where the search row was drawn in the last frame.
    #[cfg(test)]
    pub(crate) fn header_rect(&self) -> Rect {
        self.header_rect.unwrap_or(Rect::NOTHING)
    }

    /// Whether the search field has text: the window then shows the results in Messages.
    pub fn has_search(&self) -> bool {
        !self.search.trim().is_empty()
    }

    #[allow(
        clippy::too_many_lines,
        reason = "search, filter, rows and menus of one frame"
    )]
    fn show_inner(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        self.header_row(ui, HEADER_INSET);
        if state.is_hidden_pin(self.search.trim()) {
            return self.show_hidden(ui, state);
        }
        if !self.search.trim().is_empty() {
            return self.show_search(ui, state);
        }
        let search_panel_open = self.notification_chips(ui);
        ui.add_space(16.0);
        let favorite = crate::favorites::show(ui, state, &self.favorites);
        let has_history = crate::recent_panel::known(state).next().is_some()
            || !state.search_words().words.is_empty()
            || state.search_words().paused;
        if search_panel_open && has_history {
            return self.show_recent(ui, state);
        }
        let separate = state.privacy().separate_tabs();
        if !separate {
            self.tab = ChatTab::Focused;
        }
        let (picked, tab_rect) = tabs(ui, state, self.tab);
        if let Some(tab) = picked {
            self.tab = tab;
            self.strangers = false;
        }
        match label_filter(
            ui,
            state,
            self.filter,
            self.unread_only,
            self.mention_days,
            tab_rect,
        ) {
            Some(FilterPick::All) => {
                (self.filter, self.unread_only, self.mention_days) = (None, false, None);
            }
            Some(FilterPick::Mentions(days)) => self.mention_days = days,
            Some(FilterPick::Unread) => self.unread_only = !self.unread_only,
            Some(FilterPick::Label(id)) => self.filter = Some(id),
            Some(FilterPick::Manage) => self.labels.open(),
            Some(FilterPick::MarkAllRead) => {
                for c in state.conversations().filter(|c| c.has_unread()) {
                    self.out
                        .intents
                        .push(ListIntent::MarkUnread(c.id.clone(), false));
                }
            }
            None => {}
        }
        if self.strangers {
            match strangers_header(ui) {
                Some(StrangersAction::Back) => self.strangers = false,
                Some(StrangersAction::MarkAllRead) => self.out.intents.extend(
                    state
                        .strangers(self.tab)
                        .filter(|c| c.has_unread())
                        .map(|c| ListIntent::MarkUnread(c.id.clone(), false)),
                ),
                // Asks first, as "Delete" of a selection does.
                Some(StrangersAction::DeleteAll) => self
                    .select
                    .ask_delete(state.strangers(self.tab).map(|c| c.id.clone()).collect()),
                None => {}
            }
        }

        self.select.bar(ui, state, self.tab, &mut self.out.intents);
        self.undo.bar(ui);

        let (filter, unread_only) = (self.filter, self.unread_only);
        let mentions = self.mention_days;
        let wanted = |c: &Conversation| {
            passes(state, filter, unread_only, c) && mentioned_in(state, mentions, c)
        };
        let rows: Vec<Line<'_>> = if self.strangers {
            state
                .strangers(self.tab)
                .filter(|c| wanted(c))
                .map(Line::Conv)
                .collect()
        } else {
            state
                .chat_list(self.tab)
                .into_iter()
                .filter_map(|e| match e {
                    ListEntry::Conversation(c) => wanted(c).then_some(Line::Conv(c)),
                    ListEntry::Strangers { .. } if filter.is_some() || mentions.is_some() => None,
                    ListEntry::Strangers { unread: 0, .. } if unread_only => None,
                    ListEntry::Strangers {
                        count,
                        unread,
                        newest,
                    } => Some(Line::Strangers {
                        count,
                        unread,
                        newest,
                    }),
                })
                .collect()
        };
        if rows.is_empty() && favorite.is_none() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.weak(if mentions.is_some() {
                    t("list.no_mention_conversations")
                } else if unread_only {
                    t("list.no_unread_conversations")
                } else if filter.is_some() {
                    t("list.no_label_conversations")
                } else {
                    t("chats.no_conversations")
                });
            });
            return None;
        }

        let now = time_fmt::now();
        let mut clicked = favorite;
        ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            ROW_HEIGHT,
            rows.len(),
            |ui, range| {
                for line in &rows[range] {
                    match line {
                        Line::Conv(conv) => {
                            let selected = state.active() == Some(&conv.id);
                            let mut menu = MenuOutput::default();
                            let area = Rect::from_min_size(
                                ui.cursor().min,
                                vec2(ui.available_width(), ROW_HEIGHT),
                            );
                            let marked = self.favorites.contains(conv.id.as_str());
                            let picked = row(ui, state, conv, selected, now, marked, &mut menu);
                            if picked && self.select.active() {
                                self.select.toggle(&conv.id);
                            } else if picked {
                                clicked = Some(conv.id.clone());
                            }
                            self.select
                                .mark(ui, &conv.id, row_geometry(area).avatar_center);
                            if menu.favorite.is_some() {
                                self.favorite_toggle = menu.favorite.take();
                            }
                            if let Some(first) = menu.select.take() {
                                self.select.start(first);
                            }
                            self.out.intents.append(&mut menu.intents);
                            self.mute_requests.append(&mut menu.mutes);
                            if menu.confirm_delete.is_some() {
                                self.delete = menu.confirm_delete;
                            }
                            if menu.manage_labels {
                                self.labels.open();
                            }
                            if let Some((extra, conv)) = menu.extra.take() {
                                self.dialogs.open(extra, &conv, state);
                            }
                        }
                        Line::Strangers {
                            count,
                            unread,
                            newest,
                        } => {
                            if strangers_row(ui, *count, *unread, newest, now) {
                                self.strangers = true;
                            }
                        }
                    }
                }
            },
        );
        clicked
    }

    /// The "Message filtering" chips under the focused, empty search box (the original shows
    /// them in its recent-search panel). A click that moves the focus away keeps them until it
    /// is over, so the chip it lands on (or the row below) does not move under the pointer.
    fn notification_chips(&mut self, ui: &mut Ui) -> bool {
        let active = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
        if self.search_focused {
            self.chips_held = true;
        }
        let shown = crate::noti_center::entry_shown(
            self.search.is_empty(),
            self.search_focused,
            active,
            self.chips_held,
        );
        if shown && let Some(tab) = crate::noti_center::entry_chips(ui) {
            self.noti_open = Some(tab);
        }
        if !shown || (!self.search_focused && !active) {
            self.chips_held = false;
        }
        shown
    }

    /// The recent searches, in place of the list while the search box is focused and empty.
    fn show_recent(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        match crate::recent_panel::show(ui, state)? {
            crate::recent_panel::Pick::Open(conv) => {
                self.out.searched = Some(conv.clone());
                Some(conv)
            }
            crate::recent_panel::Pick::Remove(conv) => {
                self.out.forget = Some(conv);
                // The panel belongs to the search box: give it the cursor back.
                self.focus_search = true;
                None
            }
            crate::recent_panel::Pick::Search(word) => {
                self.search = word;
                self.focus_search = true;
                None
            }
            crate::recent_panel::Pick::Pause(paused) => {
                self.out.history = Some(HistoryChange::Pause(paused));
                self.focus_search = true;
                None
            }
            crate::recent_panel::Pick::ClearAll => {
                self.out.history = Some(HistoryChange::Clear);
                None
            }
        }
    }

    pub(crate) fn take_favorite_toggle(&mut self) -> Option<ConvId> {
        self.favorite_toggle.take()
    }

    pub(crate) fn take_open_settings(&mut self) -> Option<crate::dialogs::Page> {
        self.open_settings.take()
    }

    /// The phone number the search asked to look up, once.
    pub(crate) fn take_find_phone(&mut self) -> Option<String> {
        self.find_phone.take()
    }

    /// The chip the user clicked, once.
    pub fn take_noti_open(&mut self) -> Option<crate::noti_center::NotiTab> {
        self.noti_open.take()
    }

    /// Ctrl+F: puts the keyboard in the search field.
    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    /// Ctrl+N: opens the "Create group" dialog.
    /// Opens the report dialog of `conv` (the stranger warning above the chat).
    pub fn ask_report(&mut self, conv: &ConvId, state: &State) {
        self.dialogs
            .open(crate::row_dialogs::Extra::Report, conv, state);
    }

    /// Opens the delete confirmation of `conv`.
    pub fn ask_delete(&mut self, conv: ConvId) {
        self.delete = Some(conv);
    }

    /// Opens the label manager (also reached from the Tools menu).
    pub(crate) fn open_labels(&mut self) {
        self.labels.open();
    }

    pub fn open_new_group(&mut self) {
        if self.new_group.is_none() {
            self.new_group = Some(crate::new_group::NewGroupDialog::default());
        }
    }

    /// Whether the add-friend button was clicked since the last call.
    pub(crate) fn take_add_friend(&mut self) -> bool {
        std::mem::take(&mut self.add_friend)
    }

    /// The mute choices made since the last call.
    pub(crate) fn take_mutes(&mut self) -> Vec<crate::mute::MuteRequest> {
        std::mem::take(&mut self.mute_requests)
    }

    /// The conversations as listed now, top to bottom (the folded strangers line has none).
    fn listed(&self, state: &State) -> Vec<ConvId> {
        if !self.search.is_empty() {
            return state
                .conversations()
                .filter(|c| zalor_model::text::matches_search(&c.name, &self.search))
                .map(|c| c.id.clone())
                .collect();
        }
        if self.strangers {
            return state
                .strangers(self.tab)
                .filter(|c| passes(state, self.filter, self.unread_only, c))
                .filter(|c| mentioned_in(state, self.mention_days, c))
                .map(|c| c.id.clone())
                .collect();
        }
        state
            .chat_list(self.tab)
            .into_iter()
            .filter_map(|e| match e {
                ListEntry::Conversation(c) => (passes(state, self.filter, self.unread_only, c)
                    && mentioned_in(state, self.mention_days, c))
                .then(|| c.id.clone()),
                ListEntry::Strangers { .. } => None,
            })
            .collect()
    }

    /// Conversation number `n` (1 is the top one) of the list. Ctrl+1 to Ctrl+9.
    pub fn nth(&self, state: &State, n: usize) -> Option<ConvId> {
        self.listed(state).into_iter().nth(n.checked_sub(1)?)
    }

    /// The conversation `step` places below (or above, when negative) the open one, wrapping
    /// round. Ctrl+Tab and Ctrl+Shift+Tab.
    pub fn neighbour(&self, state: &State, step: i32) -> Option<ConvId> {
        let list = self.listed(state);
        if list.is_empty() {
            return None;
        }
        let len = i64::try_from(list.len()).ok()?;
        let at = state
            .active()
            .and_then(|a| list.iter().position(|c| c == a))
            .and_then(|i| i64::try_from(i).ok());
        let next = match at {
            Some(i) => (i + i64::from(step)).rem_euclid(len),
            None if step < 0 => len - 1,
            None => 0,
        };
        list.into_iter().nth(usize::try_from(next).ok()?)
    }
}

impl ChatList {
    /// The hidden chats, shown while the search field holds the hidden-chat PIN.
    fn show_hidden(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        use crate::hidden_chats::{HiddenAction, show};
        let mut open = None;
        for action in show(ui, state) {
            match action {
                HiddenAction::Open(conv) => {
                    self.search.clear();
                    open = Some(conv);
                }
                HiddenAction::Unhide(conv) => self.out.intents.push(ListIntent::Hide(conv, false)),
                HiddenAction::ChangePin => self.dialogs.open_pin(None),
                HiddenAction::Close => self.search.clear(),
            }
        }
        open
    }

    /// The global search results in place of the list. A click opens the conversation (and
    /// remembers the message to scroll to, see [`ChatList::drive`]).
    fn show_search(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        ui.add_space(4.0);
        let query = self.search.trim().to_owned();
        if self.stored_for != query {
            self.stored_for.clone_from(&query);
            self.out.commands.extend(state.search_stored(&query));
        }
        if looks_like_phone(&query) && find_phone_row(ui, &query) {
            self.find_phone = Some(query.clone());
            self.search.clear();
            return None;
        }
        if let Some(page) = crate::settings_search::show(ui, &query) {
            self.open_settings = Some(page);
            self.search.clear();
            return None;
        }
        self.search_filter.conv = self.panel.only.clone();
        // The sender filters the "All results" tab, the type the "Files" tab; the date both.
        let mut filter = self.search_filter.clone();
        if self.panel.files {
            filter.sender = None;
            filter.mention = None;
        } else {
            filter.file_type = None;
        }
        let key = (query.clone(), state.changes(), filter.clone());
        if self.cached.as_ref().is_none_or(|(k, _)| *k != key) {
            self.cached = Some((key, search_filtered(state, &query, &filter)));
        }
        let chips = if self.panel.files {
            crate::search_filter_ui::Chips::FileType
        } else {
            crate::search_filter_ui::Chips::Sender
        };
        // The people the sender chip offers: those of the query's unfiltered hits, so picking
        // one does not shrink the list.
        let sender_key = (query.clone(), state.changes());
        if self.senders.as_ref().is_none_or(|(k, _)| *k != sender_key) {
            let all = search_filtered(
                state,
                &query,
                &zalor_model::search_filter::Filter::default(),
            );
            let list = crate::search_filter_ui::senders_of(
                all.messages.iter().map(|m| &m.sender),
                state.account().map(|a| &a.user_id),
                |id| state.display_name(id).to_owned(),
            );
            self.senders = Some((sender_key, list));
        }
        let senders = self.senders.as_ref().map_or(&[][..], |(_, l)| &l[..]);
        let mut people = senders.to_vec();
        if let Some(me) = state.account().map(|a| &a.user_id)
            && !people.iter().any(|(id, _)| id == me)
        {
            people.insert(0, (me.clone(), t("search.you").to_owned()));
        }
        self.search_filter_row
            .show(ui, &mut self.search_filter, chips, &people);
        let results = &self.cached.as_ref()?.1;
        let pick = self.panel.show(ui, state, results)?;
        if let SearchPick::Narrow(conv) = pick {
            self.panel.only = conv;
            return None;
        }
        self.out.word = Some(query);
        self.search.clear();
        self.panel.only = None;
        match pick {
            SearchPick::Narrow(_) => None,
            SearchPick::Conv { conv, msg } => {
                self.out.searched = Some(conv.clone());
                if let Some(msg) = msg {
                    self.out.jump = Some((conv.clone(), msg));
                }
                Some(conv)
            }
            SearchPick::Person { user, name, avatar } => {
                // No chat yet: `drive` makes the local one, as the contacts do.
                self.out.person = Some((user, name, avatar));
                None
            }
        }
    }

    /// Hands what the user did this frame to the model: the row-menu and label intents (applied
    /// optimistically; their commands go to the client), the dialogs, and searches that need
    /// the client. Returns the message a search result asked to scroll to, with its
    /// conversation.
    pub fn drive(&mut self, ctx: &egui::Context, core: &mut ModelCore) -> Option<(ConvId, MsgId)> {
        self.out.intents.extend(self.labels.show(ctx, core.state()));
        if let Some(conv) = chat_list_menu::delete_dialog(ctx, core.state(), &mut self.delete) {
            self.out.intents.push(ListIntent::Delete(conv));
        }
        self.dialogs.show(ctx, core);
        let selection = self.select.dialogs(ctx, core.state());
        self.out.intents.extend(selection.intents);
        for command in selection.admin {
            if let Some(c) = core.state_mut().admin_command(command) {
                core.dispatch(c);
            }
        }
        self.out
            .intents
            .extend(self.pin_limit.show(ctx, core.state()));
        let now = time_fmt::now();
        for intent in std::mem::take(&mut self.out.intents) {
            if let ListIntent::DeleteLabel(id) = &intent
                && self.filter == Some(*id)
            {
                self.filter = None;
            }
            if let ListIntent::Pin(conv, true) = &intent
                && core.state().pin_blocked(conv).is_some()
            {
                self.pin_limit.open(conv.clone());
                continue;
            }
            // Hiding needs a PIN: make one first, then hide (the dialog does it once saved).
            if let ListIntent::Hide(conv, true) = &intent
                && core.state().hidden_pin() == &zalor_model::HiddenPin::NotSet
            {
                self.dialogs.open_pin(Some(conv.clone()));
                continue;
            }
            if let Some(c) = chat_list_menu::apply(core.state_mut(), intent, now)
                && let Some(c) = self.undo.hold(ctx, core.state(), c)
            {
                core.dispatch(c);
            }
        }
        self.undo.drive(ctx, core);
        core.dispatch_all(std::mem::take(&mut self.out.commands));
        if let Some((user, name, avatar)) = self.out.person.take()
            && let Some((_, commands)) =
                core.state_mut()
                    .open_direct(&user, Some(&name), avatar.as_deref())
        {
            core.dispatch_all(commands);
            self.out.searched = core.state().active().cloned();
        }
        if let Some(conv) = self.out.searched.take()
            && let Some(c) = core.state_mut().add_recent_search(&conv)
        {
            core.dispatch(c);
        }
        if let Some(word) = self.out.word.take()
            && let Some(c) = core.state_mut().add_search_word(&word)
        {
            core.dispatch(c);
        }
        match self.out.history.take() {
            Some(HistoryChange::Pause(paused)) => {
                if let Some(c) = core.state_mut().pause_search_history(paused) {
                    core.dispatch(c);
                }
            }
            Some(HistoryChange::Clear) => {
                let commands = core.state_mut().clear_search_history();
                core.dispatch_all(commands);
            }
            None => {}
        }
        if let Some(conv) = self.out.forget.take()
            && let Some(c) = core.state_mut().remove_recent_search(&conv)
        {
            core.dispatch(c);
        }
        self.out.jump.take()
    }

    /// "Copy group": the dialog with the members of `conv` picked.
    pub(crate) fn open_group_with(&mut self, user: zalor_model::UserId, name: String) {
        self.new_group = Some(crate::new_group::NewGroupDialog::with_member(user, name));
    }

    pub fn open_copy_group(&mut self, conv: ConvId) {
        self.new_group = Some(crate::new_group::NewGroupDialog::copy_of(conv));
    }

    /// Phone numbers the dialog wants looked up.
    pub fn take_phone_lookup(&mut self) -> Option<Vec<String>> {
        self.new_group.as_mut()?.take_lookup()
    }

    /// The "Create group" dialog, when open. Returns the group to create once it is confirmed.
    pub fn new_group_dialog(
        &mut self,
        ctx: &egui::Context,
        state: &State,
    ) -> Option<zalor_model::NewGroup> {
        let dialog = self.new_group.as_mut()?;
        let (group, closed) = dialog.show(ctx, state);
        if closed {
            self.new_group = None;
        }
        group
    }
}

/// Whether the label filter and the unread filter let `conv` through. The open conversation
/// stays under "Unread", so reading it does not take its row away from under the pointer.
fn passes(state: &State, label: Option<i64>, unread_only: bool, conv: &Conversation) -> bool {
    label.is_none_or(|id| state.label_of(&conv.id).is_some_and(|l| l.id == id))
        && (!unread_only || conv.has_unread() || state.active() == Some(&conv.id))
}

/// Whether the search text is a phone number: 9 to 15 digits, with the usual separators.
fn looks_like_phone(query: &str) -> bool {
    let digits = query.chars().filter(char::is_ascii_digit).count();
    (9..=15).contains(&digits)
        && query
            .chars()
            .all(|c| c.is_ascii_digit() || " +.-()".contains(c))
}

/// "Find friend via phone number": the server is asked only on the click.
fn find_phone_row(ui: &mut Ui, phone: &str) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.button(tf("search.find_phone", &[("phone", phone)]))
            .clicked()
    })
    .inner
}

/// Whether the "Mentions me" filter lets `conv` through; the open conversation stays.
fn mentioned_in(state: &State, days: Option<i64>, conv: &Conversation) -> bool {
    days.is_none_or(|days| {
        let since = Timestamp(time_fmt::now().millis() - days * 86_400_000);
        state.active() == Some(&conv.id) || state.mentioned_since(&conv.id, since)
    })
}

/// The look-back choices of "Mentions me", in days; the first one is the default.
const MENTION_DAYS: [i64; 3] = [7, 1, 30];

/// What the label filter dropdown or the "…" menu picked.
enum FilterPick {
    All,
    Unread,
    /// "Mentions me" over this many days, or off.
    Mentions(Option<i64>),
    Label(i64),
    Manage,
    MarkAllRead,
}

/// The right end of the tab row: the "Labels" dropdown and the "…" menu, as plain text and
/// icons (no button fill). Labels filters the list; "…" holds "Mark all as read".
fn label_filter(
    ui: &mut Ui,
    state: &State,
    current: Option<i64>,
    unread_only: bool,
    mention_days: Option<i64>,
    tab_row: Rect,
) -> Option<FilterPick> {
    let p = theme::palette(ui);
    let mut picked = None;
    let selected = current.and_then(|id| state.labels().iter().find(|l| l.id == id));
    let title = match selected {
        Some(l) => l.display_name(),
        None if unread_only => t("list.filter_unread").to_owned(),
        None if mention_days.is_some() => t("list.filter_mentions").to_owned(),
        None => t("list.filter_title").to_owned(),
    };
    let centre_y = tab_row.center().y - 1.0;

    // "…": 24 points wide, its right edge at the header's inset.
    let dots = Rect::from_center_size(
        Pos2::new(tab_row.max.x - HEADER_INSET - 12.0, centre_y),
        vec2(24.0, 24.0),
    );
    let response = ui
        .interact(dots, ui.scope_id().with("list-more"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("common.more"));
    if response.hovered() {
        ui.painter()
            .rect_filled(dots, CornerRadius::same(4), p.row_hover);
    }
    for dx in [-6.0, 0.0, 6.0] {
        ui.painter()
            .circle_filled(dots.center() + vec2(dx, 0.0), 1.6, p.text);
    }
    egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(170.0);
        if ui.button(t("list.mark_all_read")).clicked() {
            picked = Some(FilterPick::MarkAllRead);
            ui.close();
        }
    });

    // "Labels" with its caret, left of the dots.
    let galley = ui
        .painter()
        .layout_no_wrap(title, theme::regular(14.0), p.text);
    let caret = ui.painter().layout_no_wrap(
        icons::CARET_DOWN.to_owned(),
        FontId::proportional(18.0),
        p.text,
    );
    let right = dots.min.x - 10.0;
    let width = galley.size().x + 8.0 + caret.size().x;
    let area = Rect::from_min_size(Pos2::new(right - width, centre_y - 12.0), vec2(width, 24.0));
    let response = ui
        .interact(area, ui.scope_id().with("list-labels"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().galley(
        Pos2::new(area.min.x, centre_y - galley.size().y / 2.0),
        galley.clone(),
        Color32::PLACEHOLDER,
    );
    ui.painter().galley(
        Pos2::new(
            area.min.x + galley.size().x + 8.0,
            centre_y - caret.size().y / 2.0 + 1.0,
        ),
        caret,
        Color32::PLACEHOLDER,
    );
    egui::Popup::menu(&response)
        .show(|ui| filter_menu(ui, state, current, unread_only, mention_days, &mut picked));
    picked
}

/// The entries of the "Labels" dropdown: all, unread, each label, manage.
fn filter_menu(
    ui: &mut Ui,
    state: &State,
    current: Option<i64>,
    unread_only: bool,
    mention_days: Option<i64>,
    picked: &mut Option<FilterPick>,
) {
    ui.set_min_width(170.0);
    if ui
        .selectable_label(
            current.is_none() && !unread_only && mention_days.is_none(),
            t("list.filter_all"),
        )
        .clicked()
    {
        *picked = Some(FilterPick::All);
        ui.close();
    }
    if ui
        .selectable_label(unread_only, t("list.filter_unread"))
        .clicked()
    {
        *picked = Some(FilterPick::Unread);
        ui.close();
    }
    if ui
        .selectable_label(mention_days.is_some(), t("list.filter_mentions"))
        .clicked()
    {
        *picked = Some(FilterPick::Mentions(
            mention_days.is_none().then_some(MENTION_DAYS[0]),
        ));
        ui.close();
    }
    if let Some(current) = mention_days {
        ui.horizontal(|ui| {
            for days in MENTION_DAYS {
                let label = tf("list.mention_days", &[("n", &days.to_string())]);
                if ui.selectable_label(current == days, label).clicked() {
                    *picked = Some(FilterPick::Mentions(Some(days)));
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    for l in state.labels() {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width().max(170.0), 24.0), Sense::click());
        let p = theme::palette(ui);
        if response.hovered() || current == Some(l.id) {
            ui.painter().rect_filled(rect, 4.0, p.row_hover);
        }
        chat_list_menu::tag_glyph(
            ui.painter(),
            rect.left_center() + vec2(10.0, 0.0),
            13.0,
            chat_list_menu::label_color(&l.color),
        );
        ui.painter().text(
            rect.left_center() + vec2(26.0, 0.0),
            Align2::LEFT_CENTER,
            l.display_name(),
            theme::regular(14.0),
            p.text,
        );
        if response.clicked() {
            *picked = Some(FilterPick::Label(l.id));
            ui.close();
        }
    }
    ui.separator();
    if ui.button(t("list.manage_labels")).clicked() {
        *picked = Some(FilterPick::Manage);
        ui.close();
    }
}

/// The "@" marker: a small round badge ("you were mentioned") whose right edge is at
/// `right_center.x`. Returns its rectangle.
fn paint_mention(painter: &egui::Painter, p: &Palette, right_center: Pos2) -> Rect {
    let rect = Rect::from_center_size(right_center - vec2(9.0, 0.0), vec2(18.0, 18.0));
    painter.circle_filled(rect.center(), 9.0, p.badge);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "@",
        theme::semibold(12.0),
        Color32::WHITE,
    );
    rect
}

/// The "Focused" / "Other" tabs. Returns the tab clicked and the row's rectangle.
fn tabs(ui: &mut Ui, state: &State, current: ChatTab) -> (Option<ChatTab>, Rect) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::hover());
    let mut clicked = None;
    let mut x = rect.min.x + HEADER_INSET;
    let mut shown = vec![
        (ChatTab::Focused, t("chats.focused")),
        (ChatTab::Other, t("chats.other")),
    ];
    // Without the split there is nothing to switch between; the row keeps the label filter.
    if !state.privacy().separate_tabs() {
        shown.clear();
    }
    for (tab, label) in shown {
        let active = tab == current;
        let color = if active { p.primary } else { p.text_secondary };
        let galley = ui
            .painter()
            .layout_no_wrap(label.to_owned(), theme::semibold(14.0), color);
        let unread = tab != current && state.unread_in(tab) > 0;
        let width = galley.size().x + if unread { 10.0 } else { 0.0 };
        let hit = Rect::from_min_size(
            Pos2::new(x - 6.0, rect.min.y),
            vec2(width + 12.0, TAB_HEIGHT),
        );
        let response = ui
            .interact(hit, ui.scope_id().with(("chat-tab", label)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().galley(
            Pos2::new(x, rect.center().y - galley.size().y / 2.0),
            galley.clone(),
            Color32::PLACEHOLDER,
        );
        if unread {
            ui.painter().circle_filled(
                Pos2::new(x + galley.size().x + 6.0, rect.center().y - 5.0),
                3.5,
                p.badge,
            );
        }
        if active {
            let y = rect.max.y - 1.0;
            ui.painter().line_segment(
                [Pos2::new(x, y), Pos2::new(x + galley.size().x, y)],
                egui::Stroke::new(2.0, p.primary),
            );
        }
        if response.clicked() && !active {
            clicked = Some(tab);
        }
        x += width + 12.0;
    }
    ui.painter().hline(
        rect.x_range(),
        rect.max.y - 0.5,
        egui::Stroke::new(1.0, p.divider),
    );
    (clicked, rect)
}

enum StrangersAction {
    Back,
    MarkAllRead,
    DeleteAll,
}

/// "< Strangers" above the stranger conversations, with the folder's "…" menu.
fn strangers_header(ui: &mut Ui) -> Option<StrangersAction> {
    let p = theme::palette(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut job = LayoutJob::default();
    job.append(
        icons::CARET_LEFT,
        0.0,
        format(FontId::proportional(14.0), p.text),
    );
    job.append(
        &format!("  {}", t("chats.strangers")),
        0.0,
        format(theme::semibold(14.0), p.text),
    );
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(rect.min.x + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    let mut action = response.clicked().then_some(StrangersAction::Back);
    let dots = Rect::from_center_size(
        Pos2::new(rect.max.x - HEADER_INSET - 12.0, rect.center().y),
        vec2(24.0, 24.0),
    );
    let more = ui
        .interact(dots, ui.scope_id().with("strangers-more"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("common.more"));
    for dx in [-6.0, 0.0, 6.0] {
        ui.painter()
            .circle_filled(dots.center() + vec2(dx, 0.0), 1.6, p.text);
    }
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(170.0);
        if ui.button(t("list.mark_all_read")).clicked() {
            action = Some(StrangersAction::MarkAllRead);
            ui.close();
        }
        let delete = egui::RichText::new(t("list.delete_all")).color(p.error);
        if ui.button(delete).clicked() {
            action = Some(StrangersAction::DeleteAll);
            ui.close();
        }
    });
    action
}

/// A filled, frameless search field with a magnifier and a clear button.
pub(crate) fn search_field(ui: &mut Ui, id: &str, search: &mut String) -> egui::Response {
    let p = theme::palette(ui);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), SEARCH_HEIGHT), Sense::hover());
    let fill = if ui.visuals().dark_mode {
        p.input_bg
    } else {
        SEARCH_FILL
    };
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    ui.painter().text(
        Pos2::new(rect.min.x + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        icons::MAGNIFYING_GLASS,
        FontId::proportional(16.0),
        p.text_secondary,
    );
    let clear = !search.is_empty();
    let right_room = if clear { 28.0 } else { 8.0 };
    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.min.x + 32.0, rect.min.y),
        Pos2::new(rect.max.x - right_room, rect.max.y),
    );
    let field = ui.put(
        edit_rect,
        egui::TextEdit::singleline(search)
            .id_salt(id)
            .hint_text(t("chats.search"))
            .frame(Frame::NONE)
            .margin(egui::Margin::ZERO)
            .min_size(edit_rect.size())
            .align(Align2::LEFT_CENTER)
            .font(theme::regular(14.0))
            .desired_width(edit_rect.width()),
    );
    crate::keyboard::set(&field, crate::keyboard::Kind::Search);
    if clear {
        let x_rect = Rect::from_center_size(
            Pos2::new(rect.max.x - 16.0, rect.center().y),
            vec2(20.0, 20.0),
        );
        let response = ui
            .interact(x_rect, ui.scope_id().with((id, "clear")), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(t("chats.clear"));
        ui.painter().text(
            x_rect.center(),
            Align2::CENTER_CENTER,
            icons::X,
            FontId::proportional(14.0),
            if response.hovered() {
                p.text
            } else {
                p.text_secondary
            },
        );
        if response.clicked() {
            search.clear();
        }
    }
    field
}

/// One line of text cut with an ellipsis to `max_width`.
fn elided(ui: &Ui, job: LayoutJob, max_width: f32) -> Arc<Galley> {
    let mut job = job;
    job.wrap = TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

fn format(font: FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font,
        color,
        valign: egui::Align::Center,
        ..Default::default()
    }
}

/// The unread badge text: the count, capped at "5+" like the official client's list.
pub(crate) fn badge_label(unread: u32) -> String {
    if unread > 5 {
        "5+".to_owned()
    } else {
        unread.to_string()
    }
}

/// Splits a chat-list preview into a type icon and its text: the `[Image]`, `[Video]`,
/// `[File] name` and `[Sticker]` markers of `MessageBody::preview_text` become icons, and call
/// lines get a phone.
pub(crate) fn preview_parts(text: &str) -> (Option<&'static str>, String) {
    for (tag, key) in [
        ("[Urgent] ", "urgency.urgent"),
        ("[Important] ", "urgency.important"),
    ] {
        if let Some(rest) = text.strip_prefix(tag) {
            return (None, format!("[{}] {rest}", t(key)));
        }
    }
    if text == zalor_model::VANISHED_TEXT {
        (None, t("vanish.deleted").to_owned())
    } else if text == "[Image]" {
        (Some(icons::IMAGE), t("common.photo").to_owned())
    } else if text == "[Video]" {
        (Some(icons::VIDEO), t("preview.video").to_owned())
    } else if text == "[Sticker]" {
        (Some(icons::STICKER), t("preview.sticker").to_owned())
    } else if text == "[GIF]" {
        (Some(icons::IMAGE), t("preview.gif").to_owned())
    } else if text == "[Voice]" {
        (Some(icons::MICROPHONE), t("parts.voice_message").to_owned())
    } else if let Some(name) = text.strip_prefix("[File] ") {
        (Some(icons::FILE), name.to_owned())
    } else if let Some(name) = text.strip_prefix("[Folder] ") {
        (Some(icons::FOLDER), name.to_owned())
    } else if let Some(rest) = text.strip_prefix("[Link]") {
        (Some(icons::LINK), rest.trim_start().to_owned())
    } else if let Some(rest) = text.strip_prefix("[Location]") {
        (Some(icons::MAP_PIN), or_label(rest, t("parts.location")))
    } else if let Some(rest) = text.strip_prefix("[Contact]") {
        (Some(icons::USER), or_label(rest, t("preview.contact")))
    } else if let Some(rest) = text.strip_prefix("[Poll]") {
        (Some(icons::CHART_BAR), or_label(rest, t("parts.poll")))
    } else if let Some(rest) = text.strip_prefix("[To-do]") {
        (Some(icons::LIST_CHECKS), or_label(rest, t("preview.todo")))
    } else if text.starts_with(zalor_model::CALL_MARKER) {
        (Some(icons::PHONE), crate::call_text::localize(text))
    } else if is_call_line(text) {
        // A line cached before calls were kept as markers.
        (Some(icons::PHONE), text.to_owned())
    } else {
        (None, text.to_owned())
    }
}

/// The detail after a `[Tag]` marker, or `label` without one.
fn or_label(rest: &str, label: &str) -> String {
    let rest = rest.trim_start();
    if rest.is_empty() { label } else { rest }.to_owned()
}

/// Whether `text` looks like `CallRecord::describe` output.
fn is_call_line(text: &str) -> bool {
    let first_line = text.lines().next().unwrap_or_default();
    ["Outgoing ", "Incoming ", "Missed ", "Declined "]
        .iter()
        .any(|p| first_line.starts_with(p))
        && (first_line.contains(" call") || first_line.ends_with("call"))
        && first_line.len() < 80
}

#[allow(
    clippy::too_many_lines,
    reason = "one row: its fill, text lines and badges"
)]
fn row(
    ui: &mut Ui,
    state: &State,
    conv: &Conversation,
    selected: bool,
    now: Timestamp,
    favorite: bool,
    menu: &mut MenuOutput,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let muted = crate::mute::is_muted(ui.ctx(), conv.id.as_str(), now.millis());
    response.context_menu(|ui| {
        chat_list_menu::show_menu(ui, state, &conv.id, (muted, favorite), menu);
    });
    let p = theme::palette(ui);
    let painter = ui.painter();
    let RowGeometry {
        fill: fill_rect,
        avatar_center: center,
        text_left,
        right,
        line1,
        line2,
    } = row_geometry(rect);
    if selected {
        painter.rect_filled(fill_rect, CornerRadius::same(8), p.row_selected);
    } else if response.hovered() {
        painter.rect_filled(fill_rect, CornerRadius::same(8), p.row_hover);
    }

    crate::special_chat::avatar(ui, state, conv, center, AVATAR);

    crate::presence::dot_for(ui, state, conv, center, AVATAR);
    let unread = conv.has_unread();

    // Line 1, right: [pin] time.
    let draft = state.draft_preview(&conv.id);
    let x = paint_time_and_pin(
        painter,
        p,
        conv,
        unread,
        muted,
        now,
        right,
        line1,
        draft.is_some(),
    );

    // Line 1, left: [group icon] name.
    let mut job = LayoutJob::default();
    // A group with its own picture gets the people glyph; one without shows the cluster.
    if conv.is_group() && conv.avatar_url.is_some() {
        job.append(
            icons::USERS,
            0.0,
            format(FontId::proportional(15.0), p.text_secondary),
        );
        job.append(" ", 0.0, format(theme::regular(15.0), p.text));
    }
    let name_font = if unread {
        theme::semibold(16.0)
    } else {
        theme::regular(16.0)
    };
    crate::emoji_art::append_text(&mut job, &conv.name, 0.0, &format(name_font, p.text));
    let name = elided(ui, job, (x - 8.0 - text_left).max(20.0));
    let name_at = Pos2::new(text_left, line1 - name.size().y / 2.0);
    crate::emoji_art::paint_galley(painter, name_at, &name, p.text);

    // Line 2, right: unread badge (grey when muted; a dot for a conversation marked unread by
    // hand), or the bell-slash of a muted one, with the "@" marker to its left.
    let mut preview_right = right;
    if conv.unread > 0 {
        let badge_rect = paint_badge(
            painter,
            p,
            conv.unread,
            Pos2::new(right - 4.0, line2),
            muted,
        );
        preview_right = badge_rect.min.x - 8.0;
    } else if conv.marked_unread {
        painter.circle_filled(Pos2::new(right - 5.0, line2), 5.0, p.badge);
        preview_right = right - 18.0;
    }
    if state.has_mention(&conv.id) {
        let at = paint_mention(painter, p, Pos2::new(preview_right, line2));
        preview_right = at.min.x - 6.0;
    }

    // Line 2, left of the preview: the sending / failed icon, then the label's tag.
    let mut text_left = text_left;
    if let Some(send) = state.send_state(&conv.id) {
        let (glyph, color) = match send {
            SendState::Sending => (icons::CLOCK, p.text_secondary),
            SendState::Failed => (icons::WARNING_CIRCLE, p.error),
        };
        painter.text(
            Pos2::new(text_left + 7.0, line2),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(14.0),
            color,
        );
        text_left += 20.0;
    }
    if let Some(label) = state.label_of(&conv.id) {
        chat_list_menu::tag_glyph(
            painter,
            Pos2::new(text_left + 7.0, line2),
            13.0,
            chat_list_menu::label_color(&label.color),
        );
        text_left += 20.0;
    }

    // Line 2, left: [type icon] sender: preview, or who is typing.
    if let Some(typing) = crate::presence::list_typing(state, conv, now) {
        let galley = elided(
            ui,
            crate::presence::text_job(&typing, &format(theme::regular(14.0), p.primary)),
            (preview_right - text_left).max(20.0),
        );
        let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
        crate::presence::paint_text(painter, at, &galley);
    } else if let Some(text) = draft {
        // The draft's text, without a sender (the original's `senderName` is dropped for a draft).
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut job = LayoutJob::default();
        job.append(&flat, 0.0, format(theme::regular(14.0), p.text_secondary));
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        painter.galley(
            Pos2::new(text_left, line2 - galley.size().y / 2.0),
            galley,
            Color32::PLACEHOLDER,
        );
    } else if let Some(line) = state.reaction_line(&conv.id) {
        let color = if unread { p.text } else { p.text_secondary };
        let text = tf(
            "list.reacted",
            &[
                ("name", state.display_name(&line.user)),
                ("icon", &line.icon),
            ],
        );
        let mut job = LayoutJob::default();
        crate::emoji_art::append_text(&mut job, &text, 0.0, &format(theme::regular(14.0), color));
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
        crate::emoji_art::paint_galley(painter, at, &galley, color);
    } else if let Some(preview) = &conv.last_message {
        let prefix = if state.account().is_some_and(|a| a.user_id == preview.sender) {
            format!("{}: ", t("chats.you"))
        } else if conv.is_group() {
            format!("{}: ", state.display_name(&preview.sender))
        } else {
            String::new()
        };
        let color = if unread { p.text } else { p.text_secondary };
        let (icon, text) = preview_parts(&preview.text);
        let mut job = LayoutJob::default();
        crate::emoji_art::append_text(&mut job, &prefix, 0.0, &format(theme::regular(14.0), color));
        if let Some(icon) = icon {
            job.append(icon, 0.0, format(FontId::proportional(14.0), color));
            job.append(" ", 0.0, format(theme::regular(14.0), color));
        }
        crate::emoji_art::append_text(&mut job, &text, 0.0, &format(theme::regular(14.0), color));
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
        crate::emoji_art::paint_galley(painter, at, &galley, color);
    }
    response.clicked()
}

/// The line that stands for the folded stranger conversations: "Strangers (n)", the newest
/// one's sender and preview, its time and the unread total. Returns whether it was clicked.
fn strangers_row(
    ui: &mut Ui,
    count: usize,
    unread: u32,
    newest: &Conversation,
    now: Timestamp,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let p = theme::palette(ui);
    let painter = ui.painter();
    let RowGeometry {
        fill: fill_rect,
        avatar_center: center,
        text_left,
        right,
        line1,
        line2,
    } = row_geometry(rect);
    if response.hovered() {
        painter.rect_filled(fill_rect, CornerRadius::same(8), p.row_hover);
    }
    painter.circle_filled(center, AVATAR / 2.0, p.input_bg);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        icons::USER_PLUS,
        FontId::proportional(22.0),
        p.text_secondary,
    );
    let has_unread = unread > 0;
    let mut view = newest.clone();
    view.pin_ts = None;
    let x = paint_time_and_pin(
        painter, p, &view, has_unread, false, now, right, line1, false,
    );
    let name_font = if has_unread {
        theme::semibold(16.0)
    } else {
        theme::regular(16.0)
    };
    let mut job = LayoutJob::default();
    job.append(
        &tf("chats.strangers_n", &[("count", &count.to_string())]),
        0.0,
        format(name_font, p.text),
    );
    let name = elided(ui, job, (x - 8.0 - text_left).max(20.0));
    painter.galley(
        Pos2::new(text_left, line1 - name.size().y / 2.0),
        name,
        Color32::PLACEHOLDER,
    );
    let mut preview_right = right;
    if has_unread {
        let badge_rect = paint_badge(painter, p, unread, Pos2::new(right, line2), false);
        preview_right = badge_rect.min.x - 8.0;
    }
    let color = if has_unread { p.text } else { p.text_secondary };
    let text = newest.last_message.as_ref().map_or_else(String::new, |m| {
        let (_, text) = preview_parts(&m.text);
        text
    });
    let line = if text.is_empty() {
        newest.name.clone()
    } else {
        format!("{}: {text}", newest.name)
    };
    let mut job = LayoutJob::default();
    crate::emoji_art::append_text(&mut job, &line, 0.0, &format(theme::regular(14.0), color));
    let galley = elided(ui, job, (preview_right - text_left).max(20.0));
    let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
    crate::emoji_art::paint_galley(painter, at, &galley, color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Paints the time (and a pin for pinned conversations) right-aligned at `right` on the line
/// centred at `line1`. Returns the left edge of what it painted.
#[expect(
    clippy::too_many_arguments,
    reason = "the row's time, pin and mute state"
)]
fn paint_time_and_pin(
    painter: &egui::Painter,
    p: &Palette,
    conv: &Conversation,
    unread: bool,
    muted: bool,
    now: Timestamp,
    right: f32,
    line1: f32,
    draft: bool,
) -> f32 {
    let ts = conv
        .last_message
        .as_ref()
        .map_or(conv.last_activity, |m| m.ts);
    // An unsent draft takes the place of the time, in the warning colour (`STR_DRAFT`).
    let time = if draft {
        t("chats.draft").to_owned()
    } else if ts.millis() > 0 {
        time_fmt::list_time_relative(ts, now)
    } else {
        String::new()
    };
    let time_font = if unread {
        theme::semibold(12.0)
    } else {
        theme::regular(12.0)
    };
    let time_color = if draft {
        p.error
    } else if unread {
        p.text
    } else {
        p.text_secondary
    };
    let time_galley = painter.layout_no_wrap(time, time_font, time_color);
    let mut x = right - time_galley.size().x;
    painter.galley(
        Pos2::new(x, line1 - time_galley.size().y / 2.0),
        time_galley,
        Color32::PLACEHOLDER,
    );
    if muted {
        // The bell with a slash before the time, as the official list draws a muted chat.
        let bell = painter.layout_no_wrap(
            icons::BELL_SLASH.to_owned(),
            FontId::proportional(15.0),
            p.time_text,
        );
        x -= bell.size().x + 6.0;
        painter.galley(
            Pos2::new(x, line1 - bell.size().y / 2.0),
            bell,
            Color32::PLACEHOLDER,
        );
    }
    if conv.is_pinned() {
        let pin = painter.layout_no_wrap(
            icons::PUSH_PIN.to_owned(),
            FontId::proportional(13.0),
            p.text_secondary,
        );
        x -= pin.size().x + 6.0;
        painter.galley(
            Pos2::new(x, line1 - pin.size().y / 2.0),
            pin,
            Color32::PLACEHOLDER,
        );
    }
    x
}

/// Paints an unread badge whose right edge is at `right_center.x`, vertically centred on it.
/// `muted` draws the grey variant (for when the model knows muted conversations).
pub(crate) fn paint_badge(
    painter: &egui::Painter,
    p: &Palette,
    unread: u32,
    right_center: Pos2,
    muted: bool,
) -> Rect {
    let label = painter.layout_no_wrap(badge_label(unread), theme::semibold(11.0), Color32::WHITE);
    let size = vec2((label.size().x + 10.0).max(16.0), 16.0);
    let rect = Rect::from_min_size(
        Pos2::new(right_center.x - size.x, right_center.y - size.y / 2.0),
        size,
    );
    painter.rect_filled(
        rect,
        CornerRadius::same(8),
        if muted { p.badge_muted } else { p.badge },
    );
    painter.galley(
        rect.center() - label.size() / 2.0,
        label,
        Color32::PLACEHOLDER,
    );
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_geometry_matches_the_reference() {
        let rect = Rect::from_min_size(Pos2::new(0.0, 100.0), vec2(344.0, ROW_HEIGHT));
        let g = row_geometry(rect);
        assert_eq!(
            g.fill,
            Rect::from_min_max(Pos2::new(8.0, 104.0), Pos2::new(336.0, 174.0))
        );
        assert!((g.fill.height() - 70.0).abs() < 0.01);
        assert_eq!(g.avatar_center, Pos2::new(40.0, 139.0));
        assert!((g.text_left - 77.0).abs() < 0.01);
        assert!((g.right - 328.0).abs() < 0.01);
        assert!((g.line1 - 129.0).abs() < 0.01 && (g.line2 - 154.0).abs() < 0.01);
    }

    #[test]
    fn badge_sits_at_the_right_edge() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut rect = Rect::NOTHING;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let p = theme::palette(ui);
            rect = paint_badge(ui.painter(), p, 120, Pos2::new(300.0, 50.0), true);
        });
        out.textures_delta.clear();
        assert!((rect.max.x - 300.0).abs() < 0.01);
        assert!((rect.height() - 16.0).abs() < 0.01);
        assert!(rect.width() >= 16.0);
        assert!((rect.center().y - 50.0).abs() < 0.01);
    }

    #[test]
    fn badge_labels_cap_at_five() {
        assert_eq!(badge_label(1), "1");
        assert_eq!(badge_label(5), "5");
        assert_eq!(badge_label(6), "5+");
        assert_eq!(badge_label(100), "5+");
    }

    #[test]
    fn preview_markers_become_icons() {
        assert_eq!(
            preview_parts("[Image]"),
            (Some(icons::IMAGE), "Photo".into())
        );
        assert_eq!(
            preview_parts("[File] báo cáo.pdf"),
            (Some(icons::FILE), "báo cáo.pdf".into())
        );
        // A call the model kept as a marker is put in the window's language.
        assert_eq!(
            preview_parts("[Call] in video 0 missed"),
            (Some(icons::PHONE), "Missed video call".into())
        );
        assert_eq!(
            preview_parts("Missed call"),
            (Some(icons::PHONE), "Missed call".into())
        );
        assert_eq!(
            preview_parts("Outgoing video call · 1:05"),
            (Some(icons::PHONE), "Outgoing video call · 1:05".into())
        );
        assert_eq!(preview_parts("xin chào"), (None, "xin chào".into()));
        assert_eq!(
            preview_parts("Missed the bus, sorry"),
            (None, "Missed the bus, sorry".into())
        );
    }

    /// Draws a list with every row variant (group, pinned, unread, media preview) headless.
    #[test]
    fn rows_draw_headless() {
        use zalor_model::{Account, ClientEvent, ConversationKind, Preview, UserId};

        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut group = Conversation::new(
            ConvId::new("g"),
            ConversationKind::Group { member_count: 4 },
            "Nhóm Gia Đình",
        );
        group.unread = 120;
        group.pin_ts = Some(1);
        group.last_message = Some(Preview {
            sender: UserId::new("lan"),
            text: "[Image]".into(),
            ts: time_fmt::now(),
        });
        let mut direct = Conversation::new(
            ConvId::new("d"),
            ConversationKind::Direct {
                peer: UserId::new("an"),
            },
            "Trần Văn An",
        );
        direct.last_message = Some(Preview {
            sender: UserId::new("me"),
            text: "hẹn gặp lại".into(),
            ts: Timestamp(time_fmt::now().millis() - 3 * 86_400_000),
        });
        let mut stranger = Conversation::new(
            ConvId::new("s"),
            ConversationKind::Direct {
                peer: UserId::new("s"),
            },
            "Người lạ",
        );
        stranger.stranger = true;
        stranger.unread = 2;
        stranger.last_message = Some(Preview {
            sender: UserId::new("s"),
            text: "[Sticker]".into(),
            ts: time_fmt::now(),
        });
        let mut other = Conversation::new(
            ConvId::new("o"),
            ConversationKind::Direct {
                peer: UserId::new("o"),
            },
            "Shop",
        );
        other.tab = ChatTab::Other;
        other.marked_unread = true;
        other.last_activity = time_fmt::now();
        state.apply(ClientEvent::ConversationsLoaded(vec![
            group, direct, stranger, other,
        ]));
        assert_eq!(state.chat_list(ChatTab::Focused).len(), 3);

        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut list = ChatList::default();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(list.show(ui, &state), None);
            });
            out.textures_delta.clear();
        }
        for (tab, strangers) in [(ChatTab::Focused, true), (ChatTab::Other, false)] {
            list.tab = tab;
            list.strangers = strangers;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                list.show(ui, &state);
            });
            out.textures_delta.clear();
        }
        list.search = "zzz".into();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            list.show(ui, &state);
        });
        out.textures_delta.clear();
    }
}

#[cfg(test)]
#[path = "chat_list_tests.rs"]
mod list_tests;
