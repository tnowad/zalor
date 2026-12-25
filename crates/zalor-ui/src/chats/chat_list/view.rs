//! What the list shows: the tab or folder chosen, its rows, and the tabs (or, where the column
//! is wide, the side list) to choose it with.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::rows::{elided, format};
use super::*;
use std::borrow::Cow;
use zalor_model::organizer::arrange::Slot;
use zalor_model::{SpecialChat, organizer::arrange::Arrangement};

/// From this width of the column the folders stand beside the list instead of above it.
pub(super) const SIDE_MIN: f32 = 460.0;
/// The side list's width.
const SIDE_WIDTH: f32 = 148.0;

/// The icons a folder can have; [`zalor_model::organizer::arrange::Folder::icon`] is an index.
pub(crate) const FOLDER_ICONS: [&str; 12] = [
    icons::FOLDER,
    icons::BRIEFCASE,
    icons::STAR,
    icons::USERS,
    icons::USER,
    icons::USERS_THREE,
    icons::TAG_SIMPLE,
    icons::BELL,
    icons::LIGHTNING,
    icons::CHAT_CIRCLE,
    icons::SMILEY,
    icons::BANK,
];

pub(crate) fn folder_icon(at: u8) -> &'static str {
    FOLDER_ICONS
        .get(usize::from(at))
        .copied()
        .unwrap_or(icons::FOLDER)
}

/// One tab, as it is drawn.
pub(super) struct Tab {
    pub slot: Slot,
    pub name: Cow<'static, str>,
    pub icon: &'static str,
    /// Conversations with something unread.
    pub unread: usize,
}

/// The tabs' unread figures, for the model changes they were counted at.
#[derive(Default)]
pub(super) struct Counts {
    at: Option<(u64, u64)>,
    by: Vec<(Slot, usize)>,
}

impl Counts {
    fn refresh(&mut self, state: &State, slots: &[Slot]) {
        let at = (state.changes(), state.data_epoch());
        if self.at == Some(at) && slots.iter().all(|s| self.by.iter().any(|(t, _)| t == s)) {
            return;
        }
        self.at = Some(at);
        let folders = state.folder_unread();
        self.by = slots
            .iter()
            .map(|slot| (*slot, unread_in(state, &folders, *slot)))
            .collect();
    }

    fn of(&self, slot: Slot) -> usize {
        self.by
            .iter()
            .find(|(s, _)| *s == slot)
            .map_or(0, |(_, n)| *n)
    }
}

fn unread_in(state: &State, folders: &[(u32, usize)], slot: Slot) -> usize {
    match slot {
        Slot::Focused => state.unread_in(ChatTab::Focused),
        Slot::Other => state.unread_in(ChatTab::Other),
        Slot::MediaBox => official(state).filter(|c| c.has_unread()).count(),
        Slot::Folder(id) => folders.iter().find(|f| f.0 == id).map_or(0, |f| f.1),
    }
}

/// The Official Accounts, as the Media Box tab lists them.
fn official(state: &State) -> impl Iterator<Item = &Conversation> {
    state.conversations().filter(|c| {
        matches!(c.special, SpecialChat::Official { .. })
            && !state.is_hidden(&c.id)
            && !state.is_set_aside(&c.id)
    })
}

/// Whether the tab `slot` is there to be chosen.
fn offered(state: &State, arrangement: &Arrangement, slot: Slot) -> bool {
    match slot {
        Slot::Focused => true,
        Slot::Other => state.privacy().separate_tabs(),
        Slot::MediaBox => arrangement.media_box_tab && !state.organizer().media_box_off,
        Slot::Folder(id) => arrangement.folder(id).is_some(),
    }
}

/// The name of a tab. "Focused" is "All" while there is no "Other" to set it apart from.
pub(crate) fn slot_name(state: &State, slot: Slot) -> (Cow<'static, str>, &'static str) {
    match slot {
        Slot::Focused if state.privacy().separate_tabs() => {
            (t("chats.focused").into(), icons::CHAT_CIRCLE)
        }
        Slot::Focused => (t("chats.all").into(), icons::CHAT_CIRCLE),
        Slot::Other => (t("chats.other").into(), icons::CHAT_CIRCLE_DOTS),
        Slot::MediaBox => (t("mediabox.title").into(), icons::FOLDER),
        Slot::Folder(id) => state
            .arrangement()
            .folder(id)
            .map_or((Cow::Borrowed(""), icons::FOLDER), |f| {
                (f.name.clone().into(), folder_icon(f.icon))
            }),
    }
}

impl ChatList {
    /// The tabs there are now, in the user's order; a chosen one that has gone is left for the
    /// first. None while there is nothing to choose between.
    pub(super) fn tabs_now(&mut self, state: &State) -> Vec<Tab> {
        let arrangement = state.arrangement();
        let mut slots = arrangement.slots();
        slots.retain(|s| offered(state, arrangement, *s));
        if slots.len() < 2 {
            self.view = Slot::Focused;
            return Vec::new();
        }
        if !slots.contains(&self.view) {
            self.view = Slot::Focused;
        }
        self.counts.refresh(state, &slots);
        slots
            .into_iter()
            .map(|slot| {
                let (name, icon) = slot_name(state, slot);
                Tab {
                    slot,
                    name,
                    icon,
                    unread: self.counts.of(slot),
                }
            })
            .collect()
    }

    /// The priority tab the chosen view stands for.
    pub(super) fn priority_tab(&self) -> ChatTab {
        if self.view == Slot::Other {
            ChatTab::Other
        } else {
            ChatTab::Focused
        }
    }

    pub(super) fn choose(&mut self, slot: Slot) {
        if self.view != slot || self.folder.is_some() {
            self.view = slot;
            self.folder = None;
        }
    }

    /// The lines of the list, top to bottom.
    pub(super) fn lines<'a>(&self, state: &'a State) -> Vec<Line<'a>> {
        let filters = self.filters;
        let wanted = filters.over(state);
        let conv = |c| Line::Conv(c);
        if let Some(folder) = self.folder {
            return folder
                .members(state, self.priority_tab())
                .filter(wanted)
                .map(conv)
                .collect();
        }
        match self.view {
            Slot::MediaBox => return official(state).filter(wanted).map(conv).collect(),
            Slot::Folder(id) => {
                let Some(folder) = state.arrangement().folder(id) else {
                    return Vec::new();
                };
                return state
                    .matching(&folder.rules)
                    .filter(wanted)
                    .map(conv)
                    .collect();
            }
            Slot::Focused | Slot::Other => {}
        }
        let plain = filters.is_empty();
        // "Their message is last", "waiting to be sent" and the kinds are of chats, strangers'
        // among them: their line opens into the ones that pass.
        let unfold = filters.unanswered || filters.waiting || filters.kind != ChatKind::Any;
        let tab = self.priority_tab();
        let mut lines: Vec<Line<'a>> = state
            .chat_list_folding(tab, plain)
            .into_iter()
            .filter_map(|e| match e {
                ListEntry::Conversation(c) => wanted(&c).then_some(Line::Conv(c)),
                ListEntry::Strangers { .. }
                    if filters.label.is_some() || filters.mentions.is_some() =>
                {
                    None
                }
                ListEntry::Strangers { unread: 0, .. } if filters.unread => None,
                ListEntry::Strangers {
                    count,
                    unread,
                    newest,
                } => Some(Line::Folder {
                    folder: Folder::Strangers,
                    count,
                    unread,
                    newest,
                }),
                ListEntry::MediaBox {
                    count,
                    unread,
                    newest,
                } => Some(Line::Folder {
                    folder: Folder::MediaBox,
                    count,
                    unread,
                    newest,
                }),
            })
            .collect();
        if unfold && filters.label.is_none() && filters.mentions.is_none() {
            lines.retain(|l| {
                !matches!(
                    l,
                    Line::Folder {
                        folder: Folder::Strangers,
                        ..
                    }
                )
            });
            lines.extend(state.strangers(tab).filter(wanted).map(conv));
        }
        if plain && self.view == Slot::Focused {
            let a = state.arrangement();
            let snoozes = !a.snoozed.is_empty() || !a.messages.is_empty();
            let kept = [
                snoozes.then_some(Folder::Snoozed),
                (!a.archived.is_empty()).then_some(Folder::Archive),
            ];
            for folder in kept.into_iter().flatten() {
                let mut members = folder.members(state, ChatTab::Focused);
                let Some(newest) = members.next() else {
                    continue;
                };
                let mut count = 1;
                let mut unread = u32::from(newest.has_unread());
                for c in members {
                    count += 1;
                    unread += u32::from(c.has_unread());
                }
                lines.push(Line::Folder {
                    folder,
                    count,
                    unread,
                    newest,
                });
            }
        }
        lines
    }

    /// The row of tabs with the filter button at its right, or (`beside`) with only the name of
    /// what the side list has chosen.
    pub(super) fn tab_row(&mut self, ui: &mut Ui, state: &State, tabs: &[Tab], beside: bool) {
        let p = theme::palette(ui);
        let height = tab_height(ui);
        // Where enlarged tabs leave the filter no room, it goes on a line of its own.
        let stacked = !beside
            && !tabs.is_empty()
            && HEADER_INSET + tabs_width(ui, tabs) + FILTER_ROOM * theme::text_scale()
                > ui.available_width();
        let lines = if stacked { 2.0 } else { 1.0 };
        let size = vec2(ui.available_width(), height * lines);
        let (mut rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let below = rect.with_min_y(rect.max.y - height);
        if stacked {
            rect.max.y = below.min.y;
        }
        // The filter button first: the tabs take what it leaves.
        let room = if tabs.is_empty() {
            rect
        } else if stacked {
            below
        } else {
            rect.with_min_x(rect.min.x + rect.width() * 0.5)
        };
        let open = std::mem::take(&mut self.open_filters);
        let tabs_end = if beside { 0.0 } else { self.tabs_end };
        let (pick, left) = label_filter(ui, state, self.filters, room, open, tabs_end);
        if let Some(pick) = pick {
            self.picked(state, pick);
        }
        let strip = Rect::from_min_max(
            Pos2::new(rect.min.x + HEADER_INSET - 6.0, rect.min.y),
            Pos2::new(
                if stacked {
                    rect.max.x - space::M
                } else {
                    left - space::M
                },
                rect.max.y,
            ),
        );
        if beside {
            let (name, _) = slot_name(state, self.view);
            let mut job = LayoutJob::default();
            job.append(
                &name,
                0.0,
                format(theme::semibold(crate::tokens::text::BODY), p.text),
            );
            let galley = elided(ui, job, strip.width().max(20.0));
            ui.painter().galley(
                Pos2::new(strip.min.x + 6.0, rect.center().y - galley.size().y / 2.0),
                galley,
                Color32::PLACEHOLDER,
            );
        } else if !tabs.is_empty() {
            let moved = std::mem::replace(&mut self.shown_view, self.view) != self.view;
            let mut chosen = None;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(strip));
            child.spacing_mut().item_spacing.x = 0.0;
            // A mouse's wheel reaches the folders that do not fit.
            child.style_mut().always_scroll_the_only_direction = true;
            let view = self.view;
            let mut draw = |ui: &mut Ui| {
                ui.horizontal(|ui| {
                    for tab in tabs {
                        if strip_tab(ui, tab, tab.slot == view, height, moved) {
                            chosen = Some(tab.slot);
                        }
                    }
                });
            };
            // "Focused" and "Other" always fit; folders may need to be scrolled to.
            if tabs
                .iter()
                .all(|t| matches!(t.slot, Slot::Focused | Slot::Other))
            {
                draw(&mut child);
                // The filter's title gives way to them in the next pass.
                let end = child.min_rect().max.x;
                if (end - self.tabs_end).abs() > 0.5 {
                    self.tabs_end = end;
                    child.ctx().request_repaint();
                }
            } else {
                self.tabs_end = 0.0;
                let scrolled = ScrollArea::horizontal()
                    .id_salt("chat-tabs")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(&mut child, draw);
                finger_scroll(&child, &scrolled);
            }
            if let Some(slot) = chosen {
                self.choose(slot);
            }
        }
        ui.painter().hline(
            rect.x_range(),
            if stacked { below.max.y } else { rect.max.y } - 0.5,
            egui::Stroke::new(1.0, p.divider),
        );
    }

    /// The side list at the left of `area`; returns what is left for the chats.
    pub(super) fn side_list(&mut self, ui: &mut Ui, tabs: &[Tab], area: Rect) -> Rect {
        let p = theme::palette(ui);
        let side = area.with_max_x(area.min.x + SIDE_WIDTH);
        ui.painter().vline(
            side.max.x - 0.5,
            side.y_range(),
            egui::Stroke::new(1.0, p.divider),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(side));
        let height = input_mode::target(ui.ctx(), size::CONTROL);
        let mut chosen = None;
        let scrolled = ScrollArea::vertical()
            .id_salt("chat-side")
            .auto_shrink(false)
            .show(&mut child, |ui| {
                ui.spacing_mut().item_spacing.y = space::XXS;
                for tab in tabs {
                    if side_entry(ui, tab, tab.slot == self.view, height) {
                        chosen = Some(tab.slot);
                    }
                }
            });
        finger_scroll(&child, &scrolled);
        if let Some(slot) = chosen {
            self.choose(slot);
        }
        area.with_min_x(side.max.x)
    }
}

/// The room the filter and "more" buttons want beside the tabs, at the usual text size.
const FILTER_ROOM: f32 = 96.0;

/// What the strip's tabs take side by side, about (see [`strip_tab`]).
fn tabs_width(ui: &Ui, tabs: &[Tab]) -> f32 {
    let font = theme::semibold(crate::tokens::text::BODY);
    tabs.iter()
        .map(|tab| {
            let words = ui.painter().layout_no_wrap(
                tab.name.to_string(),
                font.clone(),
                Color32::PLACEHOLDER,
            );
            input_mode::target(ui.ctx(), words.size().x + 22.0)
        })
        .sum()
}

/// One tab of the strip: its name, and a dot (the priority tabs) or the number of unread chats.
fn strip_tab(ui: &mut Ui, tab: &Tab, active: bool, height: f32, moved: bool) -> bool {
    let p = theme::palette(ui);
    let color = if active { p.primary } else { p.text_secondary };
    let font = theme::semibold(crate::tokens::text::BODY);
    let mut job = LayoutJob::default();
    job.append(&tab.name, 0.0, format(font, color));
    let galley = elided(ui, job, 160.0);
    let count = matches!(tab.slot, Slot::Folder(_) | Slot::MediaBox) && tab.unread > 0;
    let number = count.then(|| {
        ui.painter().layout_no_wrap(
            tab.unread.to_string(),
            theme::regular(crate::tokens::text::CAPTION),
            p.text_secondary,
        )
    });
    let dot = !count && !active && tab.unread > 0;
    let extra =
        number.as_ref().map_or(0.0, |n| n.size().x + space::XS) + if dot { 10.0 } else { 0.0 };
    let width = galley.size().x + extra;
    let target = input_mode::target(ui.ctx(), width + 12.0);
    let (hit, _) = ui.allocate_exact_size(vec2(target, height), Sense::hover());
    let response = ui
        .interact(
            hit,
            ui.scope_id().with(("chat-tab", tab.slot_key())),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, &tab.name));
    focus_ring(ui, &response, hit, radius::SMALL, p.primary);
    if response.gained_focus() || (active && moved) {
        response.scroll_to_me(None);
    }
    let x = hit.min.x + 6.0;
    let text_width = galley.size().x;
    ui.painter().galley(
        Pos2::new(x, hit.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    if let Some(number) = number {
        ui.painter().galley(
            Pos2::new(
                x + text_width + space::XS,
                hit.center().y - number.size().y / 2.0,
            ),
            number,
            Color32::PLACEHOLDER,
        );
    }
    if dot {
        ui.painter().circle_filled(
            Pos2::new(x + text_width + 6.0, hit.center().y - 5.0),
            3.5,
            p.badge,
        );
    }
    if active {
        let y = hit.max.y - 1.0;
        ui.painter().line_segment(
            [Pos2::new(x, y), Pos2::new(x + text_width, y)],
            egui::Stroke::new(2.0, p.primary),
        );
    }
    response.clicked()
}

/// One entry of the side list.
fn side_entry(ui: &mut Ui, tab: &Tab, active: bool, height: f32) -> bool {
    let p = theme::palette(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, &tab.name));
    let fill = rect.shrink2(vec2(space::S, 0.0));
    if active {
        ui.painter().rect_filled(fill, radius::CARD, p.row_selected);
    } else if response.hovered() {
        ui.painter().rect_filled(fill, radius::CARD, p.row_hover);
    }
    focus_ring(ui, &response, fill, radius::CARD, p.primary);
    ui.painter().text(
        Pos2::new(fill.min.x + 14.0, rect.center().y),
        Align2::CENTER_CENTER,
        tab.icon,
        FontId::proportional(size::ICON),
        if active { p.primary } else { p.text_secondary },
    );
    let number = (tab.unread > 0).then(|| {
        ui.painter().layout_no_wrap(
            tab.unread.to_string(),
            theme::regular(crate::tokens::text::CAPTION),
            p.text_secondary,
        )
    });
    let mut right = fill.max.x - space::M;
    if let Some(number) = number {
        right -= number.size().x;
        ui.painter().galley(
            Pos2::new(right, rect.center().y - number.size().y / 2.0),
            number,
            Color32::PLACEHOLDER,
        );
        right -= space::XS;
    }
    let left = fill.min.x + 30.0;
    let mut job = LayoutJob::default();
    job.append(
        &tab.name,
        0.0,
        format(theme::regular(crate::tokens::text::BODY), p.text),
    );
    let galley = elided(ui, job, (right - left).max(20.0));
    ui.painter().galley(
        Pos2::new(left, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    response.clicked()
}

impl Tab {
    fn slot_key(&self) -> (u8, u32) {
        match self.slot {
            Slot::Focused => (0, 0),
            Slot::Other => (1, 0),
            Slot::MediaBox => (2, 0),
            Slot::Folder(id) => (3, id),
        }
    }
}
