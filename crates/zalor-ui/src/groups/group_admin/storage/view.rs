//! The dialog: tabs, filters, the list by month and the selection bar.

use std::collections::BTreeSet;

use chrono::NaiveDate;
use egui::{Context, RichText, Ui};
use zalor_model::group_admin::Action;
use zalor_model::recall::{MAX_PER_DELETE, MAX_SELECTED};
use zalor_model::{Command, ConvId, MessageWindow, State};

use super::items::{Row, file_name, file_row, link_row, media_grid};
use super::{Item, Range, Tab, by_month, collect, days, filtered, largest, month_label, senders};
use crate::components::button::Button;
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::tabs;
use crate::group_admin::{Out, glyphs, pad};
use crate::i18n::{t, tf};
use crate::message_log::human_size;
use crate::tokens::{space, text};
use crate::{modal, theme, time_fmt};

/// How many pictures a row of the media grid holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Columns {
    /// As many small tiles as fit.
    #[default]
    Auto,
    Three,
    Four,
}

impl Columns {
    const ALL: [Self; 3] = [Self::Auto, Self::Three, Self::Four];

    fn label(self) -> &'static str {
        match self {
            Self::Auto => t("gadmin.tiles_small"),
            Self::Three => t("gadmin.tiles_3"),
            Self::Four => t("gadmin.tiles_4"),
        }
    }
}

/// The open storage view.
pub struct StorageView {
    pub conv: ConvId,
    pub tab: Tab,
    pub sender: Option<zalor_model::UserId>,
    pub range: Range,
    pub columns: Columns,
    /// Selection mode, and the rows ticked in it.
    pub selecting: bool,
    pub selected: BTreeSet<u64>,
    /// The day picked in "Jump to date", until the list has scrolled there.
    pub jump: Option<NaiveDate>,
    /// "Delete" was pressed and waits for the answer.
    confirm_delete: bool,
    /// The items for the conversation and window revision they were built from.
    cache: Option<(u64, Vec<Item>)>,
}

impl StorageView {
    pub fn new(conv: ConvId, tab: Tab) -> Self {
        Self {
            conv,
            tab,
            sender: None,
            range: Range::Any,
            columns: Columns::Auto,
            selecting: false,
            selected: BTreeSet::new(),
            jump: None,
            confirm_delete: false,
            cache: None,
        }
    }

    fn items(&mut self, state: &State) -> &[Item] {
        let window = state.messages(&self.conv);
        let rev = window.map_or(0, MessageWindow::rev);
        if self.cache.as_ref().is_none_or(|(r, _)| *r != rev) {
            let items = window.map_or_else(Vec::new, |w| collect(w.iter()));
            // Rows that are gone cannot stay selected.
            self.selected.retain(|u| items.iter().any(|i| i.uid == *u));
            self.cache = Some((rev, items));
        }
        self.cache.as_ref().map_or(&[], |(_, i)| i.as_slice())
    }

    pub(in crate::groups::group_admin) fn show(&mut self, ctx: &Context, state: &State) -> Out {
        let mut out = Out::default();
        let ((), closed) = modal::show_pinned(
            ctx,
            "group-admin-storage",
            t("gadmin.storage_title"),
            720.0,
            true,
            |ui, _| self.body(ui, state, &mut out),
            |_| {},
        );
        out.close |= closed;
        out
    }

    fn body(&mut self, ui: &mut Ui, state: &State, out: &mut Out) {
        let p = theme::palette(ui);
        let items = self.items(state).to_vec();
        ui.add_space(space::M);
        self.tab_bar(ui, &items);
        ui.add_space(space::XS);
        let now = time_fmt::now();
        self.filters(ui, state, &items);
        let mut shown = filtered(&items, self.tab, self.sender.as_ref(), self.range, now);
        ui.add_space(space::XS);
        pad(ui, |ui| {
            let mut count = tf("gadmin.storage_count", &[("n", &shown.len().to_string())]);
            if self.tab == Tab::Largest {
                let total = shown.iter().map(|i| i.size).sum();
                count = format!("{count} · {}", human_size(total));
            }
            ui.label(RichText::new(count).color(p.text_secondary));
        });
        if !shown.is_empty() {
            pad(ui, |ui| self.selection_bar(ui, state, &shown, out));
        }
        ui.separator();
        if shown.is_empty() {
            EmptyState::new(self.tab.empty()).show(ui);
            self.older(ui, state, out);
            ui.add_space(space::XXL);
            return;
        }
        if self.tab == Tab::Largest {
            largest(&mut shown);
            for item in &shown {
                self.row(ui, state, item, out);
            }
        } else {
            self.months(ui, state, &shown, out);
        }
        self.older(ui, state, out);
        ui.add_space(space::L);
    }

    fn tab_bar(&mut self, ui: &mut Ui, items: &[Item]) {
        let labels = Tab::ALL.map(|tab| {
            if tab == Tab::Largest {
                return (tab, tab.label().to_owned());
            }
            let n = items.iter().filter(|i| i.tab == tab).count();
            (tab, format!("{} ({n})", tab.label()))
        });
        let entries: Vec<(Tab, &str)> = labels.iter().map(|(t, l)| (*t, l.as_str())).collect();
        pad(ui, |ui| {
            if tabs::show_wrapped(ui, "group-admin-storage-tabs", &entries, &mut self.tab) {
                // The sender may not have sent anything of this kind.
                self.sender = None;
                self.confirm_delete = false;
                self.selected.clear();
            }
        });
    }

    fn filters(&mut self, ui: &mut Ui, state: &State, items: &[Item]) {
        let p = theme::palette(ui);
        let all = state.may(&self.conv, Action::ViewMembers);
        let mut people = vec![(None, t("gadmin.all_senders").to_owned())];
        people.extend(
            senders(items, self.tab)
                .into_iter()
                .filter(|u| all || state.role_of(&self.conv, u).is_admin())
                .map(|u| {
                    let name = state.display_name(&u).to_owned();
                    (Some(u), name)
                }),
        );
        let ranges = Range::ALL.map(|r| (r, r.label()));
        let columns = Columns::ALL.map(|c| (c, c.label()));
        let now = time_fmt::now();
        let dates = days(&filtered(
            items,
            self.tab,
            self.sender.as_ref(),
            self.range,
            now,
        ));
        pad(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(glyphs::FUNNEL).color(p.text_secondary));
                Dropdown::new("group-admin-storage-sender", t("gadmin.all_senders")).show(
                    ui,
                    &people,
                    &mut self.sender,
                );
                Dropdown::new("group-admin-storage-range", t("gadmin.range_any")).show(
                    ui,
                    &ranges,
                    &mut self.range,
                );
                if self.tab != Tab::Largest && !dates.is_empty() {
                    let today = time_fmt::local_date(now);
                    let entries: Vec<(Option<NaiveDate>, String)> = dates
                        .iter()
                        .map(|d| {
                            let label =
                                today.map_or_else(String::new, |t| time_fmt::day_label(*d, t));
                            (Some(*d), label)
                        })
                        .collect();
                    let mut pick = None;
                    Dropdown::new("group-admin-storage-jump", t("gadmin.jump_date"))
                        .placeholder(t("gadmin.jump_date"))
                        .show(ui, &entries, &mut pick);
                    if pick.is_some() {
                        self.jump = pick;
                    }
                }
                if self.tab == Tab::Media {
                    Dropdown::new("group-admin-storage-tiles", t("gadmin.tiles")).show(
                        ui,
                        &columns,
                        &mut self.columns,
                    );
                }
            });
        });
    }

    /// "Select", or what can be done with the ticked items.
    fn selection_bar(&mut self, ui: &mut Ui, state: &State, shown: &[&Item], out: &mut Out) {
        if !self.selecting {
            if Button::text(t("gadmin.select")).show(ui).clicked() {
                self.selecting = true;
            }
            return;
        }
        let picked: Vec<&&Item> = shown
            .iter()
            .filter(|i| self.selected.contains(&i.uid))
            .collect();
        let mut uids: Vec<u64> = picked.iter().map(|i| i.uid).collect();
        uids.sort_unstable();
        uids.dedup();
        let blocked = state.sharing_blocked(&self.conv);
        let (forwardable, deletable) = allowed(state, &self.conv, &uids);
        if !deletable {
            self.confirm_delete = false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tf("select.count", &[("n", &uids.len().to_string())]));
            if Button::text(t("gadmin.select_all")).show(ui).clicked() {
                self.selected.extend(shown.iter().map(|i| i.uid));
            }
            // Block sharing stops copies of photos and videos, and forwarding; files may
            // still be downloaded.
            let savable: Vec<&Item> = picked
                .iter()
                .map(|i| **i)
                .filter(|i| i.url.is_some() && i.tab != Tab::Links)
                .filter(|i| !blocked || i.tab != Tab::Media)
                .collect();
            if Button::secondary(t("gadmin.save"))
                .enabled(!savable.is_empty())
                .show(ui)
                .clicked()
            {
                for item in savable {
                    if let Some(url) = &item.url {
                        out.raw.push(Command::SaveFile {
                            url: url.clone(),
                            name: file_name(item),
                        });
                    }
                }
                self.stop_selecting();
            }
            if Button::secondary(t("gadmin.forward"))
                .enabled(forwardable)
                .show(ui)
                .clicked()
            {
                out.forward = Some((self.conv.clone(), uids.clone()));
                out.close = true;
            }
            if Button::danger(t("gadmin.delete_for_me"))
                .enabled(deletable)
                .show(ui)
                .clicked()
            {
                self.confirm_delete = true;
            }
            if Button::text(t("common.cancel")).show(ui).clicked() {
                self.stop_selecting();
            }
        });
        if uids.len() > MAX_PER_DELETE {
            let n = MAX_PER_DELETE.to_string();
            ui.label(tf("recall.delete_too_many", &[("n", &n)]));
        }
        if self.confirm_delete {
            ui.horizontal_wrapped(|ui| {
                let n = uids.len().to_string();
                ui.label(tf("gadmin.delete_confirm", &[("n", &n)]));
                if Button::danger(t("common.delete")).show(ui).clicked() {
                    out.delete
                        .extend(uids.iter().map(|u| (self.conv.clone(), *u)));
                    self.stop_selecting();
                }
                if Button::secondary(t("common.cancel")).show(ui).clicked() {
                    self.confirm_delete = false;
                }
            });
        }
    }

    fn stop_selecting(&mut self) {
        self.selecting = false;
        self.confirm_delete = false;
        self.selected.clear();
    }

    fn months(&mut self, ui: &mut Ui, state: &State, shown: &[&Item], out: &mut Out) {
        let p = theme::palette(ui);
        // The newest item on or before the picked day.
        let target = self.jump.take().and_then(|day| {
            shown
                .iter()
                .find(|i| time_fmt::local_date(i.ts).is_some_and(|d| d <= day))
                .map(|i| i.uid)
        });
        for (month, list) in by_month(shown) {
            ui.add_space(space::M);
            pad(ui, |ui| {
                ui.label(
                    RichText::new(month.map_or_else(String::new, month_label))
                        .font(theme::semibold(text::SMALL))
                        .color(p.text_secondary),
                );
            });
            if self.tab == Tab::Media {
                let row = Row {
                    conv: &self.conv,
                    selected: self.selecting.then_some(&mut self.selected),
                    scroll_to: target,
                };
                media_grid(ui, state, row, self.columns, &list, out);
            } else {
                for item in list {
                    if target == Some(item.uid) {
                        ui.scroll_to_cursor(Some(egui::Align::TOP));
                    }
                    self.row(ui, state, item, out);
                }
            }
        }
    }

    /// One file, voice message or link; in the largest list, also a photo or video.
    fn row(&mut self, ui: &mut Ui, state: &State, item: &Item, out: &mut Out) {
        let row = Row {
            conv: &self.conv,
            selected: self.selecting.then_some(&mut self.selected),
            scroll_to: None,
        };
        if item.tab == Tab::Links {
            link_row(ui, state, row, item, out);
        } else {
            file_row(ui, state, row, item, out);
        }
    }

    /// The view covers what is loaded: a way to load further back.
    fn older(&self, ui: &mut Ui, state: &State, out: &mut Out) {
        let Some(window) = state.messages(&self.conv) else {
            return;
        };
        if !window.has_older() {
            return;
        }
        ui.add_space(space::M);
        ui.vertical_centered(|ui| {
            if window.is_loading_older() {
                ui.spinner();
            } else if Button::secondary(t("gadmin.load_older")).show(ui).clicked() {
                out.older = Some(self.conv.clone());
            }
        });
    }
}

/// Whether the ticked messages may be forwarded, and deleted: the message log's limits on a
/// selection hold here too.
fn allowed(state: &State, conv: &ConvId, uids: &[u64]) -> (bool, bool) {
    (
        uids.len() <= MAX_SELECTED && state.can_forward_all(conv, uids),
        !uids.is_empty() && uids.len() <= MAX_PER_DELETE,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_has_the_logs_limits() {
        let (state, conv) = (State::default(), ConvId::new("u:1"));
        let uids: Vec<u64> = (0..=MAX_PER_DELETE as u64).collect();
        assert!(!allowed(&state, &conv, &[]).1);
        assert!(allowed(&state, &conv, &uids[..MAX_PER_DELETE]).1);
        assert!(!allowed(&state, &conv, &uids).1);
        assert!(!allowed(&state, &conv, &uids[..1]).0, "no such message");
    }
}
