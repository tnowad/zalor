//! The folders of the chat list: the conversations with strangers and the "Media Box" of
//! Official Accounts, each one line that opens into its own list.

use egui::text::LayoutJob;
use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Response, Role, Sense, Ui, WidgetInfo, vec2,
};
use zalor_model::{ChatTab, ConvId, Conversation, State, Timestamp};

use super::rows::{elided, format, more_button, paint_time_and_pin};
use super::{
    Bulk, ChatList, HEADER_INSET, ListIntent, badge, chat_row_height, preview_parts, t, tab_height,
    tf,
};
use crate::components::badge::Badge;
use crate::components::list_row::{RowGeometry, geometry as row_geometry};
use crate::components::{focus_ring, menu_body};
use crate::tokens::size::AVATAR;
use crate::tokens::{radius, size, text};
use crate::{icons, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Folder {
    Strangers,
    MediaBox,
    Archive,
    Snoozed,
}

impl Folder {
    pub(super) fn title_key(self) -> &'static str {
        match self {
            Self::Strangers => "chats.strangers",
            Self::MediaBox => "mediabox.title",
            Self::Archive => "archive.title",
            Self::Snoozed => "snooze.title",
        }
    }

    fn counted_key(self) -> &'static str {
        match self {
            Self::Strangers => "chats.strangers_n",
            Self::MediaBox => "mediabox.title_n",
            Self::Archive => "archive.title_n",
            Self::Snoozed => "snooze.title_n",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Strangers => icons::USER_PLUS,
            Self::MediaBox => icons::FOLDER,
            Self::Archive => icons::DOWNLOAD_SIMPLE,
            Self::Snoozed => icons::ALARM,
        }
    }

    pub(super) fn members(
        self,
        state: &State,
        tab: ChatTab,
    ) -> Box<dyn Iterator<Item = &Conversation> + '_> {
        match self {
            Self::Strangers => Box::new(state.strangers(tab)),
            Self::MediaBox => Box::new(state.media_box(tab)),
            // From the archive's own entries, not a look at every chat on every frame.
            Self::Archive => {
                let mut archived: Vec<&Conversation> = state
                    .arrangement()
                    .archived
                    .keys()
                    .filter(|id| state.is_archived(id) && !state.is_hidden(id))
                    .filter_map(|id| state.conversation(id))
                    .collect();
                archived.sort_by(|a, b| {
                    b.last_activity
                        .cmp(&a.last_activity)
                        .then_with(|| a.id.cmp(&b.id))
                });
                Box::new(archived.into_iter())
            }
            Self::Snoozed => Box::new(
                state
                    .snoozes()
                    .into_iter()
                    .filter_map(move |(id, _)| state.conversation(&id)),
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FolderAction {
    Back,
    MarkAllRead,
    DeleteAll,
    /// Media Box only: keep it at the top, or not.
    Pin(bool),
    /// Media Box only: list Official Accounts as ordinary chats.
    TurnOff,
    /// Archive only: whether new messages bring chats back.
    ArchiveStays(bool),
    /// Snoozed only: every snooze is cancelled.
    Unsnooze,
}

/// The entries of a folder's menu, from its header or (Media Box) its line.
fn menu_items(
    ui: &mut Ui,
    folder: Folder,
    pinned: bool,
    stays: bool,
    action: &mut Option<FolderAction>,
) {
    let mut item = |ui: &mut Ui, label: &str, chosen: FolderAction| {
        let clicked = match chosen {
            FolderAction::DeleteAll => crate::components::menu::danger(ui, crate::icons::X, label),
            FolderAction::Pin(_) => {
                crate::components::menu::entry(ui, crate::icons::PUSH_PIN, label)
            }
            FolderAction::MarkAllRead => {
                crate::components::menu::entry(ui, crate::icons::CHECKS, label)
            }
            FolderAction::TurnOff => {
                crate::components::menu::entry(ui, crate::icons::BELL_SLASH, label)
            }
            FolderAction::ArchiveStays(_) => {
                crate::components::menu::entry(ui, crate::icons::DOWNLOAD_SIMPLE, label)
            }
            _ => crate::components::menu::entry(ui, crate::icons::ALARM, label),
        }
        .clicked();
        if clicked {
            *action = Some(chosen);
            ui.close();
        }
    };
    if folder == Folder::MediaBox {
        let pin = if pinned {
            "mediabox.unpin"
        } else {
            "mediabox.pin"
        };
        item(ui, t(pin), FolderAction::Pin(!pinned));
    }
    item(ui, t("list.mark_all_read"), FolderAction::MarkAllRead);
    if folder == Folder::MediaBox {
        item(ui, t("mediabox.turn_off"), FolderAction::TurnOff);
    }
    match folder {
        Folder::Strangers | Folder::MediaBox => {
            item(ui, t("list.delete_all"), FolderAction::DeleteAll);
        }
        Folder::Archive => {
            let key = if stays {
                "archive.make_return"
            } else {
                "archive.make_stay"
            };
            item(ui, t(key), FolderAction::ArchiveStays(!stays));
        }
        Folder::Snoozed => item(ui, t("snooze.cancel_all"), FolderAction::Unsnooze),
    }
}

impl ChatList {
    /// The header of the open folder. A folder that emptied or was switched off closes.
    pub(super) fn folder_header(&mut self, ui: &mut Ui, state: &State) {
        let Some(folder) = self.folder else {
            return;
        };
        if folder.members(state, self.priority_tab()).next().is_none() {
            self.folder = None;
            return;
        }
        let pinned = state.organizer().media_box_pinned;
        let stays = state.arrangement().archive_stays;
        if let Some(action) = header(ui, folder, (pinned, stays)) {
            self.folder_action(state, folder, action);
        }
    }

    pub(super) fn folder_line(
        &mut self,
        ui: &mut Ui,
        state: &State,
        folder: Folder,
        line: (usize, u32, &Conversation),
        now: Timestamp,
    ) {
        let pinned = folder == Folder::MediaBox && state.organizer().media_box_pinned;
        let mut response = folder_row(ui, folder, line, pinned, now);
        if response.clicked() {
            self.folder = Some(folder);
        }
        if folder == Folder::MediaBox {
            let mut action = None;
            crate::components::row_swipe::opens_menu(ui, &mut response);
            response.context_menu(|ui| {
                menu_body(ui, |ui| menu_items(ui, folder, pinned, false, &mut action));
            });
            if let Some(action) = action {
                self.folder_action(state, folder, action);
            }
        }
    }

    /// The conversations of `folder` the list shows: those the filters let through.
    pub(super) fn folder_shown(&self, state: &State, folder: Folder) -> Vec<ConvId> {
        folder
            .members(state, self.priority_tab())
            .filter(|c| self.filters.passes(state, c))
            .map(|c| c.id.clone())
            .collect()
    }

    pub(super) fn folder_action(&mut self, state: &State, folder: Folder, action: FolderAction) {
        match action {
            FolderAction::Back => self.folder = None,
            // What a filter hides is left alone, here and below.
            FolderAction::MarkAllRead => {
                let mut unread = self.folder_shown(state, folder);
                unread.retain(|id| state.conversation(id).is_some_and(Conversation::has_unread));
                if !unread.is_empty() {
                    self.out.intents.push(ListIntent::Bulk(Bulk::Read, unread));
                }
            }
            FolderAction::ArchiveStays(stays) => self.out.archive_stays = Some(stays),
            FolderAction::Unsnooze => {
                let shown = self.folder_shown(state, folder);
                if !shown.is_empty() {
                    self.out
                        .intents
                        .push(ListIntent::Bulk(Bulk::Unsnooze, shown));
                }
            }
            // Asks first, as "Delete" of a selection does.
            FolderAction::DeleteAll => {
                let shown = self.folder_shown(state, folder);
                self.select.ask_delete(shown);
            }
            FolderAction::Pin(on) => self.out.media_box_pin = Some(on),
            FolderAction::TurnOff => {
                self.out.media_box_off = true;
                self.folder = None;
            }
        }
    }
}

/// "< Strangers" or "< Media Box" above the folder's conversations, with its "…" menu.
fn header(ui: &mut Ui, folder: Folder, (pinned, stays): (bool, bool)) -> Option<FolderAction> {
    let p = theme::palette(ui);
    let height = tab_height(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, t(folder.title_key())));
    focus_ring(ui, &response, rect, radius::SMALL, p.primary);
    let mut job = LayoutJob::default();
    job.append(
        icons::CARET_LEFT,
        0.0,
        format(FontId::proportional(size::ICON_SMALL), p.text),
    );
    job.append(
        &format!("  {}", t(folder.title_key())),
        0.0,
        format(theme::semibold(text::BODY), p.text),
    );
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(rect.min.x + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    let mut action = response.clicked().then_some(FolderAction::Back);
    let more = more_button(ui, rect.max.x - HEADER_INSET, rect.center().y);
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(170.0);
        menu_body(ui, |ui| {
            menu_items(ui, folder, pinned, stays, &mut action);
        });
    });
    action
}

/// The line that stands for a folder: its name and count, the newest conversation's sender and
/// preview, its time and the unread total.
fn folder_row(
    ui: &mut Ui,
    folder: Folder,
    (count, unread, newest): (usize, u32, &Conversation),
    pinned: bool,
    now: Timestamp,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), chat_row_height(ui)),
        Sense::click(),
    );
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let title = tf(folder.counted_key(), &[("count", &count.to_string())]);
    let p = theme::palette(ui);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &title));
    focus_ring(
        ui,
        &response,
        row_geometry(rect).fill,
        radius::CARD,
        p.primary,
    );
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
        painter.rect_filled(fill_rect, CornerRadius::same(radius::CARD), p.row_hover);
    }
    painter.circle_filled(center, AVATAR / 2.0, p.input_bg);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        folder.icon(),
        FontId::proportional(size::ICON_LARGE),
        p.text_secondary,
    );
    let has_unread = unread > 0;
    let mut view = newest.clone();
    view.pin_ts = pinned.then_some(1);
    let x = paint_time_and_pin(
        painter, p, &view, has_unread, false, now, right, line1, false, true,
    );
    let name_font = if has_unread {
        theme::semibold(text::TITLE)
    } else {
        theme::regular(text::TITLE)
    };
    let mut job = LayoutJob::default();
    job.append(&title, 0.0, format(name_font, p.text));
    let name = elided(ui, job, (x - 8.0 - text_left).max(20.0));
    painter.galley(
        Pos2::new(text_left, line1 - name.size().y / 2.0),
        name,
        Color32::PLACEHOLDER,
    );
    let mut preview_right = right;
    if has_unread {
        let badge_rect =
            Badge::new(unread)
                .cap(badge::CAP_CHAT_LIST)
                .paint(painter, p, Pos2::new(right, line2));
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
    crate::emoji_art::append_text(
        &mut job,
        &line,
        0.0,
        &format(theme::regular(text::BODY), color),
    );
    let galley = elided(ui, job, (preview_right - text_left).max(20.0));
    let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
    crate::emoji_art::paint_galley(painter, at, &galley, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
