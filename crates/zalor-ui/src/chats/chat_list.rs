//! The chat list: search, avatar, name, last message, time and unread badge
//! (docs/ui-reference.md §3).

use crate::components::badge::{self, Badge};
use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::{RowGeometry, chat_row_height, geometry as row_geometry};
use crate::components::scroll::finger_scroll;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{focus_ring, menu_body, place};
use crate::i18n::{t, tf};
use crate::tokens::size::AVATAR;
use crate::tokens::{radius, size, space};
use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Pos2, Rect, Response, Role, ScrollArea, Sense,
    TextFormat, Ui, WidgetInfo, vec2,
};
use zalor_model::search::SearchJob;
use zalor_model::{
    ChatTab, Command, ConnectionState, ConvId, Conversation, ListEntry, MsgId, SendState, State,
    Timestamp,
};

use zalor_model::organizer::arrange::{ChatKind, Slot};

use crate::chat_list_menu::{self, Bulk, LabelManager, ListIntent, MenuOutput};
use crate::model::ModelCore;
use crate::search_panel::{SearchPanel, SearchPick};
use crate::theme::{self, Palette};
use crate::{icons, input_mode, time_fmt};

/// Row pitch: the 70 px selection fill plus a 4 px gap above and below.
/// The margin of the list's frame in `app/mod.rs` (`list_frame`). The list bleeds over it so its
/// rows and dividers run edge to edge like the reference; set both to 0 if that margin goes.
const FRAME_MARGIN: egui::Vec2 = vec2(8.0, 12.0);
/// Inset of the header's controls (search, tabs) from the list's edges.
const HEADER_INSET: f32 = 16.0;
/// Space above the search field: the reference puts it 16 px from the top.
const HEADER_TOP: f32 = 16.0;

/// The height of the tab row and the "Strangers" line.
fn tab_height(ui: &Ui) -> f32 {
    input_mode::target(ui.ctx(), size::CONTROL)
}

/// The people the global search's sender chip offers for a query and model revision.
type SenderCache = ((String, u64), Vec<(zalor_model::UserId, String)>);

/// How long results stand after the model changed under an unchanged search: the search walks
/// every loaded message, far too much to repeat for every message arriving.
const SEARCH_REFRESH: f64 = 1.0;

/// Messages a search looks through in one frame (a few milliseconds); the rest waits for the
/// next ones.
const SEARCH_SLICE: usize = 4_000;

/// A search under way.
struct Searching {
    query: String,
    filter: zalor_model::search_filter::Filter,
    /// [`State::changes`] and [`State::data_epoch`] when it began.
    revision: (u64, u64),
    job: SearchJob,
    /// The results asked for, while `job` is the unfiltered one the sender chip needs too.
    results: Option<zalor_model::search::SearchResults>,
}

/// A search and its results.
struct SearchCache {
    query: String,
    filter: zalor_model::search_filter::Filter,
    /// [`State::changes`] and [`State::data_epoch`] when it ran.
    revision: (u64, u64),
    /// The frame time it ran at.
    at: f64,
    /// [`State::stored_rev`] when it ran: an answer is shown at once.
    stored: u64,
    results: zalor_model::search::SearchResults,
}

#[derive(Default)]
#[allow(clippy::struct_excessive_bools, reason = "independent one-frame flags")]
pub struct ChatList {
    search: String,
    /// The tab (or side-list entry) chosen, and the one drawn last (to bring it into view).
    view: Slot,
    shown_view: Slot,
    /// Where "Focused" and "Other" ended in the last pass; 0 while folders are scrolled.
    tabs_end: f32,
    counts: view::Counts,
    /// Showing the conversations behind the "Strangers" or "Media Box" line.
    folder: Option<Folder>,
    /// The "Create group" dialog, while open.
    new_group: Option<crate::new_group::NewGroupDialog>,
    /// The global search results, while the search field has text.
    panel: SearchPanel,
    /// The global search's sender / type and date filters, and the row that edits them.
    search_filter: zalor_model::search_filter::Filter,
    search_filter_row: crate::search_filter_ui::FilterRow,
    senders: Option<SenderCache>,
    /// The further pages of results scrolled to.
    pages: global_search::Pages,
    filters: Filters,
    /// Open the filter menu on the next frame.
    open_filters: bool,
    /// The folders dialog.
    folder_dialog: crate::folder_dialog::FolderDialog,
    /// The last action on several chats, while it can be taken back.
    undoable: crate::reversal::Undoable,
    /// The delete confirmation, while open.
    delete: Option<ConvId>,
    /// The "you can pin at most N" dialog.
    pin_limit: crate::pin_limit::PinLimitDialog,
    labels: LabelManager,
    /// What the history on this device was last asked for: the words and the filter.
    stored_for: Option<(String, zalor_model::search_filter::Filter)>,
    /// [`State::removals`] the results shown were made with.
    seen_removals: u64,
    /// The last search box text the keys' place belongs to.
    keys_for: String,
    /// The arrows and Enter pressed in the search box this frame.
    result_keys: crate::search_panel::Keys,
    /// An input method is composing in the search box: its keys are its own.
    composing: bool,
    /// "Unread only", the chip of the search.
    search_unread: bool,
    /// A result chosen by a shortcut, opened when the list is next drawn.
    stepped: Option<SearchPick>,
    /// The last search: what was asked, of which model, and what it found.
    cached: Option<SearchCache>,
    searching: Option<Searching>,
    /// How many searches have run.
    searches: u32,
    /// Put the cursor in the search field on the next frame ([`ChatList::focus_search`]).
    focus_search: bool,
    /// The search field's id, to take the focus from it.
    search_field: Option<egui::Id>,
    /// Where the search row was drawn last frame (the banners must stay clear of it).
    header_rect: Option<Rect>,
    /// Mute choices made in a row's right-click menu, until the window takes them.
    mute_requests: Vec<crate::mute::MuteRequest>,
    /// The add-friend button was clicked; the window takes it and opens the Contacts search.
    add_friend: bool,
    /// The header's "Catch up" button was pressed.
    catch_up_open: bool,
    /// The search box had the focus this frame, and the "Message filtering" chips under it are
    /// kept until the click that moved the focus is over ([`crate::noti_center`]).
    search_focused: bool,
    chips_held: bool,
    /// The conversation just returned was opened from the hidden chats, behind their PIN.
    pin_passed: bool,
    /// The quick contacts, as the settings have them (set by the window each frame).
    pub(crate) favorites: Arc<std::collections::BTreeSet<String>>,
    /// The conversation to mark or unmark, until the window takes it.
    favorite_toggle: Option<ConvId>,
    /// The conversation to give a window of its own, until the window takes it.
    window_wanted: Option<ConvId>,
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
    /// A search to save, or to take off the saved ones.
    save: Option<String>,
    unsave: Option<String>,
    history: Option<HistoryChange>,
    /// The Media Box line pinned or unpinned, and the folder switched off.
    media_box_pin: Option<bool>,
    media_box_off: bool,
    archive_stays: Option<bool>,
    /// A person found by search with no chat yet: their id, name and picture.
    person: Option<(zalor_model::UserId, String, Option<String>)>,
}

enum HistoryChange {
    Pause(bool),
    Clear,
}

/// What a list line is: a conversation, or a folder of them.
enum Line<'a> {
    Conv(&'a Conversation),
    Folder {
        folder: Folder,
        count: usize,
        unread: u32,
        newest: &'a Conversation,
    },
}

/// The narrowest the search field is left beside the header's buttons while it has words.
const CRAMPED_SEARCH: f32 = 160.0;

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
        let side = input_mode::target(ui.ctx(), size::CONTROL);
        let row = ui.horizontal(|ui| {
            let spacing = ui.spacing_mut();
            spacing.item_spacing.x = 0.0;
            ui.add_space(inset);
            let width = (ui.available_width() - inset - space::S - 3.0 * side - 4.0).max(80.0);
            // A zoomed phone: what is being typed needs the whole row.
            let cramped = !self.search.is_empty() && width < CRAMPED_SEARCH;
            let width = if cramped {
                (ui.available_width() - inset).max(80.0)
            } else {
                width
            };
            ui.allocate_ui(vec2(width, side), |ui| {
                let field = TextField::search("zalor-chat-search", &mut self.search)
                    .hint(t("chats.search"))
                    .style(FieldStyle::Filled)
                    .show(ui);
                self.search_focused = field.has_focus();
                self.search_field = Some(field.id);
                self.composing = egui::text_edit::TextEditState::load(ui.ctx(), field.id)
                    .is_some_and(|s| s.preedit().is_some());
                if std::mem::take(&mut self.focus_search) {
                    field.request_focus();
                }
            });
            if cramped {
                return;
            }
            ui.add_space(space::S);
            if IconButton::new(icons::LIGHTNING, t("catchup.title"))
                .show(ui)
                .clicked()
            {
                self.catch_up_open = true;
            }
            ui.add_space(space::XXS);
            // The add-friend flow lives on the Contacts page: the window opens it.
            let add_friend = |p: &egui::Painter, c, color| {
                crate::widgets::thin_glyph(p, c, icons::USER_PLUS, 20.0, color);
            };
            if IconButton::painted(t("chats.add_friend"), &add_friend)
                .show(ui)
                .clicked()
            {
                self.add_friend = true;
            }
            ui.add_space(space::XXS);
            let create = |p: &egui::Painter, c, color| {
                crate::widgets::paint_users_plus(p, c, 20.0, color);
            };
            if IconButton::painted(t("chats.create_group"), &create)
                .active(self.new_group.is_some())
                .show(ui)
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

    /// Whether the list is searching: text in the field, or the cursor in it.
    pub(crate) fn search_open(&self) -> bool {
        !self.search.is_empty() || self.search_focused
    }

    /// Empties the search field and takes the cursor out of it.
    pub(crate) fn close_search(&mut self, ctx: &egui::Context) {
        self.search.clear();
        self.search_focused = false;
        self.focus_search = false;
        self.chips_held = false;
        if let Some(id) = self.search_field {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }

    /// Whether several conversations are being picked.
    pub(crate) fn selecting(&self) -> bool {
        self.select.active()
    }

    /// Ctrl+Shift+M: only the unread chats, or all again.
    pub(crate) fn toggle_unread_filter(&mut self) {
        self.filters.unread = !self.filters.unread;
    }

    /// Quitting: what waits for "Undo" to pass is sent now.
    pub(crate) fn settle_undo(&mut self, core: &mut ModelCore) {
        self.undoable.settle(core);
    }

    /// Opens the filter menu (from the keyboard).
    pub(crate) fn open_filters(&mut self) {
        self.open_filters = true;
    }

    #[cfg(test)]
    pub(crate) fn open_folders(&mut self) {
        self.folder_dialog.open();
    }

    #[cfg(test)]
    pub(crate) fn open_archive(&mut self) {
        self.folder = Some(folder::Folder::Archive);
    }

    #[cfg(test)]
    pub(crate) fn open_media_box(&mut self) {
        self.folder = Some(folder::Folder::MediaBox);
    }

    #[cfg(test)]
    pub(crate) fn open_snoozed(&mut self) {
        self.folder = Some(folder::Folder::Snoozed);
    }

    #[cfg(test)]
    pub(crate) fn start_selection(&mut self, conv: ConvId) {
        self.select.start(conv);
    }

    pub(crate) fn end_selection(&mut self) {
        self.select.cancel();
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
        self.take_result_keys(ui);
        self.header_row(ui, HEADER_INSET);
        if state.hidden_withheld() {
            self.withheld_notice(ui, state);
            return None;
        }
        if state.is_hidden_pin(self.search.trim()) {
            return self.show_hidden(ui, state);
        }
        if !self.search.trim().is_empty() {
            return self.show_search(ui, state);
        }
        // Results that were closed are not shown again: the next ones are asked anew.
        self.stepped = None;
        self.stored_for = None;
        self.cached = None;
        let search_panel_open = self.notification_chips(ui);
        ui.add_space(space::XL);
        let favorite = crate::favorites::show(ui, state, &self.favorites);
        let has_history = crate::recent_panel::known(state).next().is_some()
            || !state.search_words().words.is_empty()
            || !state.search_words().saved.is_empty()
            || state.search_words().paused;
        if search_panel_open && has_history {
            return self.show_recent(ui, state);
        }
        let tabs = self.tabs_now(state);
        // Folders stand beside the chats where there is room; the two priority tabs alone
        // stay above them.
        let beside = ui.available_width() >= view::SIDE_MIN
            && tabs
                .iter()
                .any(|t| matches!(t.slot, Slot::Folder(_) | Slot::MediaBox));
        self.tab_row(ui, state, &tabs, beside);
        let clicked = if beside {
            let area = ui.available_rect_before_wrap();
            let rest = self.side_list(ui, &tabs, area);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rest));
            child.shrink_clip_rect(rest);
            self.chats(&mut child, state, favorite)
        } else {
            self.chats(ui, state, favorite)
        };
        ui.allocate_space(ui.available_size());
        clicked
    }

    /// The bars above the chats, then the chats. `favorite` is the quick contact clicked.
    #[allow(clippy::too_many_lines, reason = "the rows and their menus")]
    fn chats(&mut self, ui: &mut Ui, state: &State, favorite: Option<ConvId>) -> Option<ConvId> {
        self.folder_header(ui, state);
        if let Some(chip) = self.filters.show_chips(ui, state) {
            self.filters.remove(chip);
        }
        let tab = self.priority_tab();
        self.select.bar(ui, state, tab, &mut self.out.intents);
        self.undo.bar(ui);
        self.undoable.bar(ui);

        let rows = self.lines(state);
        if rows.is_empty() && favorite.is_none() {
            // Only with nothing loaded at all is the list still coming; an empty tab, or a
            // list that is all archived or snoozed, is not.
            let nothing_loaded = state.conversations().next().is_none();
            let offline = state.connection_reported()
                && !matches!(state.connection(), ConnectionState::Online);
            let loading = matches!(state.connection(), ConnectionState::Connecting);
            let (said, next) = if !self.filters.is_empty() {
                (self.filters.nothing_found(), None)
            } else if matches!(self.view, Slot::Folder(_) | Slot::MediaBox) {
                (t("folders.empty"), None)
            } else if !nothing_loaded && tab == ChatTab::Other {
                (t("words.chats_other_empty"), None)
            } else if !nothing_loaded {
                (
                    t("words.chats_none_here"),
                    Some(t("words.chats_none_here_next")),
                )
            } else if loading {
                crate::components::loading::show(ui, Some(t("words.chats_loading")));
                return None;
            } else if offline {
                (
                    t("words.chats_offline"),
                    Some(t("words.chats_offline_next")),
                )
            } else {
                (
                    t("chats.no_conversations"),
                    Some(t("chats.no_conversations_next")),
                )
            };
            let mut empty = EmptyState::new(said);
            if let Some(next) = next {
                empty = empty.detail(next);
            }
            empty.show(ui);
            return None;
        }
        crate::diagnostics::hints::show(ui, crate::diagnostics::hints::Hint::ChatList);

        let now = time_fmt::now();
        let snoozed = self.folder == Some(Folder::Snoozed);
        let mut clicked = favorite;
        let row_height = chat_row_height(ui);
        let scrolled = ScrollArea::vertical()
            .id_salt((
                "chat-rows",
                self.view_key(),
                self.folder.map(Folder::title_key),
            ))
            .auto_shrink(false)
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                for line in &rows[range] {
                    match line {
                        Line::Conv(conv) => {
                            let selected = state.active() == Some(&conv.id);
                            let mut menu = MenuOutput::default();
                            let area = Rect::from_min_size(
                                ui.cursor().min,
                                vec2(ui.available_width(), row_height),
                            );
                            let marked = self.favorites.contains(conv.id.as_str());
                            let note = snoozed
                                .then(|| state.snoozed_until(&conv.id))
                                .flatten()
                                .map(|at| {
                                    let time = crate::group_tools::time::when(at);
                                    tf("snooze.until", &[("time", &time)])
                                });
                            let picked = row(
                                ui,
                                state,
                                conv,
                                selected,
                                now,
                                marked,
                                note.as_deref(),
                                &mut menu,
                            );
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
                            if menu.window.is_some() {
                                self.window_wanted = menu.window.take();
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
                        Line::Folder {
                            folder,
                            count,
                            unread,
                            newest,
                        } => {
                            self.folder_line(ui, state, *folder, (*count, *unread, newest), now);
                        }
                    }
                }
            });
        finger_scroll(ui, &scrolled);
        clicked
    }

    fn view_key(&self) -> (u8, u32) {
        match self.view {
            Slot::Focused => (0, 0),
            Slot::Other => (1, 0),
            Slot::MediaBox => (2, 0),
            Slot::Folder(id) => (3, id),
        }
    }

    /// What the filter button and the "…" menu asked for.
    fn picked(&mut self, state: &State, pick: FilterPick) {
        let f = &mut self.filters;
        let kind = |now: ChatKind, asked| if now == asked { ChatKind::Any } else { asked };
        match pick {
            FilterPick::All => *f = Filters::default(),
            FilterPick::Mentions(days) => f.mentions = days,
            FilterPick::Unread => f.unread = !f.unread,
            FilterPick::Label(id) => f.label = Some(id),
            FilterPick::Groups => f.kind = kind(f.kind, ChatKind::Groups),
            FilterPick::People => f.kind = kind(f.kind, ChatKind::People),
            FilterPick::Unanswered => f.unanswered = !f.unanswered,
            FilterPick::Waiting => f.waiting = !f.waiting,
            FilterPick::ManageLabels => self.labels.open(),
            FilterPick::ManageFolders => self.folder_dialog.open(),
            FilterPick::Open(folder) => {
                self.view = Slot::Focused;
                self.folder = Some(folder);
            }
            FilterPick::MarkAllRead => {
                let unread = state
                    .conversations()
                    .filter(|c| c.has_unread() && state.counts_unread(&c.id))
                    .map(|c| c.id.clone())
                    .collect();
                self.out.intents.push(ListIntent::Bulk(Bulk::Read, unread));
            }
        }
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
            crate::recent_panel::Pick::Unsave(saved) => {
                self.out.unsave = Some(saved);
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

    pub(crate) fn take_window_wanted(&mut self) -> Option<ConvId> {
        self.window_wanted.take()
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

    /// Whether the "Catch up" button was clicked since the last call.
    pub(crate) fn take_catch_up_open(&mut self) -> bool {
        std::mem::take(&mut self.catch_up_open)
    }

    /// Whether the add-friend button was clicked since the last call.
    pub(crate) fn take_add_friend(&mut self) -> bool {
        std::mem::take(&mut self.add_friend)
    }

    /// The mute choices made since the last call.
    pub(crate) fn take_mutes(&mut self) -> Vec<crate::mute::MuteRequest> {
        std::mem::take(&mut self.mute_requests)
    }

    /// In place of the chats while nothing says which of them are hidden.
    fn withheld_notice(&mut self, ui: &mut Ui, state: &State) {
        if !state.hidden_check_failed() {
            EmptyState::new(t("chats.hidden_checking")).show(ui);
            return;
        }
        EmptyState::new(t("chats.hidden_failed")).show(ui);
        ui.vertical_centered(|ui| {
            if Button::secondary(t("common.retry")).show(ui).clicked() {
                self.out.intents.push(ListIntent::RetryHidden);
            }
            ui.add_space(space::XL);
            let warning = egui::RichText::new(t("chats.show_anyway_warning"))
                .color(crate::theme::palette(ui).text_secondary);
            ui.add(egui::Label::new(warning).wrap());
            if Button::secondary(t("chats.show_anyway")).show(ui).clicked() {
                self.out.intents.push(ListIntent::ShowAnyway);
            }
        });
    }

    /// The conversations as listed now, top to bottom (the folded strangers line has none).
    fn listed(&self, state: &State) -> Vec<ConvId> {
        if !self.search.is_empty() {
            return state
                .conversations()
                .filter(|c| !state.is_hidden(&c.id))
                .filter(|c| zalor_model::text::matches_search(&c.name, &self.search))
                .map(|c| c.id.clone())
                .collect();
        }
        self.lines(state)
            .into_iter()
            .filter_map(|line| match line {
                Line::Conv(c) => Some(c.id.clone()),
                Line::Folder { .. } => None,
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
    pub(crate) fn take_pin_passed(&mut self) -> bool {
        std::mem::take(&mut self.pin_passed)
    }

    /// The hidden chats, shown while the search field holds the hidden-chat PIN.
    fn show_hidden(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        use crate::hidden_chats::{HiddenAction, show};
        crate::calls::call_tools::mark_private(ui.ctx());
        let mut open = None;
        for action in show(ui, state) {
            match action {
                HiddenAction::Open(conv) => {
                    self.search.clear();
                    self.pin_passed = true;
                    open = Some(conv);
                }
                HiddenAction::Unhide(conv) => self.out.intents.push(ListIntent::Hide(conv, false)),
                HiddenAction::ChangePin => self.dialogs.open_pin(None),
                HiddenAction::Close => self.search.clear(),
            }
        }
        open
    }

    /// Searches anew when this query and filter were not searched yet, or the model has
    /// changed and the results are [`SEARCH_REFRESH`] old, a slice per frame. A new query or
    /// filter drops the old results at once; a refresh shows them until it is done. Meanwhile a
    /// chat hidden since is taken out of what is shown.
    fn search_again(
        &mut self,
        ctx: &egui::Context,
        state: &State,
        query: &str,
        filter: zalor_model::search_filter::Filter,
    ) {
        let now = ctx.input(|i| i.time);
        let revision = (state.changes(), state.data_epoch());
        let asked = |q: &str, f: &zalor_model::search_filter::Filter, at: (u64, u64)| {
            q == query && *f == filter && at.1 == revision.1
        };
        if self
            .searching
            .as_ref()
            .is_some_and(|s| !asked(&s.query, &s.filter, s.revision))
        {
            self.searching = None;
        }
        // A further page is the same search: what is shown stays while it is made.
        let same_search = |f: &zalor_model::search_filter::Filter| {
            let more = filter.more;
            zalor_model::search_filter::Filter { more, ..f.clone() } == filter
        };
        if self.cached.as_ref().is_some_and(|c| {
            c.query != query || c.revision.1 != revision.1 || !same_search(&c.filter)
        }) {
            self.cached = None;
        }
        if self.senders.as_ref().is_some_and(|(k, _)| k.0 != query) {
            self.senders = None;
        }
        if let Some(c) = &mut self.cached
            && c.revision.0 != revision.0
        {
            let shown = |conv: &ConvId| !state.is_hidden(conv);
            let results = &mut c.results;
            results.messages.retain(|h| shown(&h.conv));
            results.per_conv.retain(|h| shown(&h.conv));
            for hits in [&mut results.contacts, &mut results.groups] {
                hits.retain(|h| h.conv.as_ref().is_none_or(shown));
            }
        }
        if self.searching.is_none() {
            if let Some(c) = self.cached.as_ref().filter(|c| c.filter == filter) {
                if c.revision.0 == revision.0 {
                    return;
                }
                let answered = c.stored != state.stored_rev();
                let wait = if answered {
                    0.0
                } else {
                    c.at + SEARCH_REFRESH - now
                };
                if wait > 0.0 {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
                    return;
                }
            }
            self.searching = Some(Searching {
                query: query.to_owned(),
                filter: filter.clone(),
                revision,
                job: SearchJob::new(state, query, filter),
                results: None,
            });
        }
        self.search_slice(ctx, state, now);
    }

    /// One frame's share of the search under way.
    fn search_slice(&mut self, ctx: &egui::Context, state: &State, now: f64) {
        let Some(mut run) = self.searching.take() else {
            return;
        };
        let Some(found) = run.job.step(state, SEARCH_SLICE) else {
            self.searching = Some(run);
            ctx.request_repaint();
            return;
        };
        self.searches += 1;
        // The people the sender chip offers: those of the query's unfiltered hits, so picking
        // one does not shrink the list. With no filter the results already are those.
        let sender_key = (run.query.clone(), run.revision.0);
        let outdated = self.senders.as_ref().is_none_or(|(k, _)| *k != sender_key);
        let unfiltered = zalor_model::search_filter::Filter::default();
        if outdated && run.results.is_none() && run.filter != unfiltered {
            run.job = SearchJob::new(state, &run.query, unfiltered);
            run.results = Some(found);
            self.searching = Some(run);
            ctx.request_repaint();
            return;
        }
        if outdated {
            let list = crate::search_filter_ui::senders_of(
                found.messages.iter().map(|m| &m.sender),
                state.account().map(|a| &a.user_id),
                |id| state.display_name(id).to_owned(),
            );
            self.senders = Some((sender_key, list));
        }
        self.cached = Some(SearchCache {
            query: run.query,
            filter: run.filter,
            revision: run.revision,
            at: now,
            stored: state.stored_rev(),
            results: run.results.unwrap_or(found),
        });
        // Show them: what was drawn this frame came before.
        ctx.request_repaint();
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
        self.folder_dialog.show(ctx, core);
        let now = time_fmt::now();
        let changes = core.state().changes();
        if let Some(stays) = self.out.archive_stays.take() {
            core.state_mut().set_archive_stays(stays);
        }
        let account = core.state().account().map(|a| &a.user_id);
        if let Some((text, arranged)) = crate::snooze::take_done(ctx, account) {
            let reversal = crate::reversal::Reversal::arrangement(text, arranged);
            self.undoable.offer(ctx, core, reversal);
        }
        let back = self.undoable.drive(ctx, core, &mut self.mute_requests);
        self.out.intents.extend(back);
        for intent in std::mem::take(&mut self.out.intents) {
            if let ListIntent::Bulk(bulk, convs) = intent {
                let mutes = &mut self.mute_requests;
                if let Some(reversal) = crate::reversal::run(ctx, core, bulk, convs, mutes) {
                    self.undoable.offer(ctx, core, reversal);
                }
                continue;
            }
            if let ListIntent::DeleteLabel(id) = &intent
                && self.filters.label == Some(*id)
            {
                self.filters.label = None;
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
        wake(ctx, core);
        if core.state().changes() != changes {
            core.reschedule();
        }
        self.forward(core);
        self.out.jump.take()
    }

    /// Passes the rest of what the list asked for on to the model.
    fn forward(&mut self, core: &mut ModelCore) {
        if let Some(pinned) = self.out.media_box_pin.take() {
            core.state_mut().organize(|o| {
                o.media_box_pinned = pinned;
                true
            });
        }
        if std::mem::take(&mut self.out.media_box_off) {
            core.state_mut().organize(|o| {
                o.media_box_off = true;
                true
            });
        }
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
        if let Some(text) = self.out.save.take()
            && let Some(c) = core.state_mut().save_search(&text)
        {
            core.dispatch(c);
        }
        if let Some(text) = self.out.unsave.take()
            && let Some(c) = core.state_mut().remove_saved_search(&text)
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
    }

    /// Sends what an "Undo" held back once its time is up, also while the list is not on
    /// screen.
    pub(crate) fn settle_held(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        self.undoable.expire(ctx, core);
        self.undo.drive(ctx, core);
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

/// Keeps the list up with the snoozes: a repaint when the next one is due, and where there is
/// no reminder thread (no notifications) it brings the chats back itself.
fn wake(ctx: &egui::Context, core: &mut ModelCore) {
    // Planned messages, where no reminder thread does it (the web).
    if let Some(at) = core.state().next_planned() {
        if !core.reminds() {
            let now = time_fmt::now();
            let commands = core.state_mut().run_planned(now);
            core.dispatch_all(commands);
        }
        let wait = u64::try_from(at - time_fmt::now().millis()).unwrap_or(0) + 500;
        ctx.request_repaint_after(std::time::Duration::from_millis(wait.min(60_000)));
    }
    let Some(at) = core.state().next_snooze() else {
        return;
    };
    let now = time_fmt::now();
    if at <= now && !core.reminds() {
        core.state_mut().take_due_snoozes(now);
    }
    let wait = u64::try_from(at.millis() - now.millis()).unwrap_or(0) + 500;
    ctx.request_repaint_after(std::time::Duration::from_millis(wait.min(60_000)));
}

mod filters;
use filters::Filters;
mod global_search;
mod view;
pub(crate) use view::{FOLDER_ICONS, slot_name};
mod folder;
use folder::Folder;
mod rows;
#[cfg(test)]
use rows::looks_like_phone;
pub(crate) use rows::preview_parts;
use rows::{FilterPick, label_filter, row};
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "chat_list_tests.rs"]
mod list_tests;

#[cfg(test)]
#[path = "lists_size_tests.rs"]
mod size_tests;

#[cfg(test)]
#[path = "chat_list/organise_tests.rs"]
mod organise_tests;
