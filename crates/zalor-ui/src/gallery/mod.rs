//! The gallery: what is shared in every chat, by month, from what is on this device
//! ([`zalor_model::gallery`]). The page draws and asks; the app does ([`Action`]).

mod dialogs;
mod grid;
mod prefs;
mod similar_ui;
#[cfg(test)]
pub(crate) use similar_ui::LOOKED;
mod view;
mod worker;

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use egui::{Context, Key, Modifiers, RichText, Ui};
use zalor_model::gallery::{GalleryItem, GalleryKind};
use zalor_model::{ConvId, MsgId, State, Timestamp, UserId};

pub use prefs::GalleryPrefs;
use view::{Filter, ItemKey, When};

use crate::CopyGroup;
use crate::components::button::Button;
use crate::components::dropdown::Dropdown;
use crate::components::icon_button::IconButton;
use crate::components::toast::Toast;
use crate::i18n::{t, tf};
use crate::image_viewer::ViewerItem;
use crate::tokens::{pad, space, text};
use crate::{icons, theme, time_fmt};

/// How long a deletion can be taken back.
pub(crate) const UNDO_SECONDS: f64 = 5.0;
/// From this many items, arrivals are listed at most once a second.
const LONG: usize = 20_000;
/// The most items selected at once: what is done with them is shown and checked every frame.
const MAX_SELECT: usize = 500;
/// No message has more items than this (its links).
const MAX_PARTS: u8 = 8;
/// The most messages saved in one go.
const MAX_SAVE: usize = 200;
/// Below this width the filters are behind a button.
const NARROW: f32 = 600.0;

/// What the page asks the app to do.
#[derive(Clone, PartialEq)]
pub(crate) enum Action {
    Jump(ConvId, MsgId),
    /// Save these (url, file name).
    Save(Vec<(String, String)>),
    Forward {
        picks: Vec<(ConvId, MsgId)>,
        targets: Vec<ConvId>,
        note: String,
    },
    DeleteForMe(Vec<(ConvId, MsgId)>),
    /// Remove the downloaded files of these addresses; the messages stay.
    RemoveCopies(Vec<String>),
    /// Ask what of these messages can be deleted and forwarded.
    Check(Vec<(ConvId, MsgId)>),
    /// Duplicates from the review, to be looked at again where they are deleted.
    RemoveLookalikes(Vec<CopyGroup>),
    FindSimilar,
    CloseSimilar,
    View(Vec<ViewerItem>, usize),
    Video(String, String),
    CloudStorage,
}

/// What the app knows that the page does not.
#[derive(Clone, Copy)]
pub(crate) struct Cx {
    pub now: i64,
    /// Downloaded copies can be removed (not on the web).
    pub copies: bool,
    /// The app can show the "On this day" notification.
    pub notifications: bool,
    /// The bottom bar has no room for Cloud storage: it is offered here.
    pub cloud: bool,
}

/// A deletion that waits to be undone.
struct Pending {
    due: f64,
    what: Action,
    /// Whose it is: another account never sends it.
    account: UserId,
    hidden: BTreeSet<ItemKey>,
}

/// What a list was built from.
#[derive(Clone, PartialEq)]
struct Built {
    account: Option<UserId>,
    revision: u64,
    removals: u64,
    filter: Filter,
    chats: u64,
    pending: usize,
    prefs: GalleryPrefs,
    day: i64,
}

#[derive(Default)]
#[expect(clippy::struct_excessive_bools, reason = "separate states of one page")]
pub(crate) struct Gallery {
    filter: Filter,
    view: view::View,
    built: Option<Built>,
    built_at: i64,
    /// Arrivals wait to be listed.
    late: bool,
    /// What the worker was last asked for and has not answered.
    asked: Option<Built>,
    lists: worker::Worker<(Built, view::View)>,
    /// Something left or was hidden since the list on screen was made.
    stale: bool,
    /// "On this day" is counted for the notification: for whom and when.
    counts: worker::Worker<(UserId, i64, usize)>,
    counted: Option<(UserId, i64)>,
    count: Option<usize>,
    /// The messages the open dialog has asked about.
    checking: Option<Vec<(ConvId, MsgId)>>,
    /// The list of chats that block sharing has been asked for.
    pub(crate) sharing_asked: bool,
    grid: grid::Grid,
    selection: BTreeSet<ItemKey>,
    selecting: bool,
    show_filters: bool,
    dialog: Option<dialogs::Dialog>,
    similar: similar_ui::Review,
    pending: Option<Pending>,
    undo: bool,
    /// The window is going away: the held deletion is done now.
    flush: bool,
    toast: Toast,
    /// A removal from the device that did not do all it was asked, and for whom.
    notice: Option<(UserId, String)>,
    /// [`Cx::notifications`], for the choices dialog.
    notifications: bool,
}

impl Gallery {
    /// Escape, or the phone's back button, closes one thing of the page.
    pub(crate) fn back(&mut self) -> bool {
        if self.dialog.take().is_some() {
        } else if self.similar.open {
            self.similar.open = false;
        } else if self.selecting {
            self.stop_selecting();
        } else {
            return false;
        }
        true
    }

    /// Whether [`Self::back`] would do something.
    pub(crate) fn has_layer(&self) -> bool {
        self.dialog.is_some() || self.similar.open || self.selecting
    }

    fn stop_selecting(&mut self) {
        self.selecting = false;
        self.selection.clear();
        self.grid.reset_gestures();
    }

    /// Selects the first two items and opens one of the dialogs, for the screenshots.
    #[cfg(test)]
    pub(crate) fn show_dialog(&mut self, which: &str) {
        self.selecting = true;
        self.selection = self
            .view
            .items
            .iter()
            .take(2)
            .map(|i| view::key(i))
            .collect();
        let picks: Vec<_> = self
            .view
            .items
            .iter()
            .take(2)
            .map(|i| (i.conv.clone(), i.msg.clone()))
            .collect();
        self.dialog = Some(match which {
            "forward" => dialogs::Dialog::forward(picks),
            "delete" => dialogs::Dialog::Delete(picks),
            "remove" => dialogs::Dialog::RemoveCopies(vec!["u".to_owned()]),
            _ => dialogs::Dialog::Memories,
        });
    }

    #[cfg(test)]
    pub(crate) fn review_similar(&mut self) {
        self.similar.open();
    }

    /// Do not wait out the held deletion: what was shown as deleted must not come back
    /// because the window was closed. Acted on by the next [`Self::drive`].
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Keeps the next lists from arriving, or lets them.
    #[cfg(test)]
    pub(crate) fn hold_lists(&mut self, held: bool) {
        self.lists.held = held;
    }

    /// The messages of the list on screen, newest first.
    #[cfg(test)]
    pub(crate) fn listed(&self) -> Vec<&str> {
        self.view.items.iter().map(|i| i.msg.as_str()).collect()
    }

    #[cfg(test)]
    pub(crate) fn counted(&self) -> (usize, Option<usize>) {
        (self.counts.sent, self.count)
    }

    pub(crate) fn flush(&mut self) {
        self.flush = self.pending.is_some();
    }

    /// The deletion whose time is up. Taken back, or dropped when the app is locked or another
    /// account is signed in: what was not sent then is never sent later.
    pub(crate) fn drive(&mut self, ctx: &Context, state: &State, locked: bool) -> Option<Action> {
        // What is being made when the app locks is thrown away, and made again after.
        if locked && (self.asked.is_some() || self.built.is_some()) {
            self.lists = worker::Worker::default();
            self.counts = worker::Worker::default();
            (self.asked, self.built, self.counted) = (None, None, None);
        }
        let account = state.account().map(|a| &a.user_id);
        let pending = self.pending.as_ref()?;
        if std::mem::take(&mut self.undo) || locked || account != Some(&pending.account) {
            if let Some(Pending {
                what: Action::RemoveLookalikes(groups),
                ..
            }) = self.pending.take()
            {
                self.similar.restored(&removed_by(&groups));
            }
            ctx.request_repaint();
            return None;
        }
        let left = pending.due - ctx.input(|i| i.time);
        if left > 0.0 && !std::mem::take(&mut self.flush) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            return None;
        }
        self.pending.take().map(|p| p.what)
    }

    /// Holds `what` back for [`UNDO_SECONDS`]; the one held before is done now.
    fn hold(
        &mut self,
        ctx: &Context,
        state: &State,
        what: Action,
        hidden: BTreeSet<ItemKey>,
        out: &mut Vec<Action>,
    ) {
        let Some(account) = state.account() else {
            return;
        };
        out.extend(self.pending.take().map(|p| p.what));
        self.pending = Some(Pending {
            due: ctx.input(|i| i.time) + UNDO_SECONDS,
            what,
            account: account.user_id.clone(),
            hidden,
        });
        self.built = None;
    }

    fn wanted(&self, state: &State, prefs: &GalleryPrefs, now: i64) -> Built {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for c in state.conversations() {
            (c.id.as_str(), state.is_hidden(&c.id)).hash(&mut hasher);
        }
        Built {
            account: state.account().map(|a| a.user_id.clone()),
            revision: state.gallery().revision(),
            removals: state.gallery().removals(),
            filter: self.filter.clone(),
            chats: hasher.finish(),
            pending: self.pending.as_ref().map_or(0, |p| p.hidden.len()),
            prefs: prefs.clone(),
            day: day_number(now),
        }
    }

    /// Takes in a list the worker has made, and asks for another when something it shows
    /// changed. The one on screen stays until then.
    fn refresh(&mut self, ctx: &Context, state: &State, prefs: &GalleryPrefs, now: i64) {
        let want = self.wanted(state, prefs, now);
        self.ask(ctx, state, &want, now);
        // Without a thread the answer is there already.
        if let Some((built, view)) = self.lists.poll() {
            self.take(&want, built, view);
            self.ask(ctx, state, &want, now);
        }
        // What is on screen may hold what has left: it is passed over when drawn.
        self.stale = self.built.as_ref().is_none_or(|b| {
            b.account != want.account
                || b.removals != want.removals
                || b.chats != want.chats
                || b.pending != want.pending
        });
    }

    fn ask(&mut self, ctx: &Context, state: &State, want: &Built, now: i64) {
        let over = self.view.expires.is_some_and(|at| at <= now);
        if !over && self.built.as_ref() == Some(want) {
            return;
        }
        // While one is on its way, only what makes it useless is worth a newer one.
        let only_more = |old: &Built| {
            Built {
                revision: want.revision,
                ..old.clone()
            } == *want
        };
        if self.asked.as_ref().is_some_and(only_more) {
            return;
        }
        // A burst of new messages in a very long gallery is listed once a second.
        if !over
            && self.built.as_ref().is_some_and(only_more)
            && self.view.items.len() > LONG
            && now < self.built_at + 1_000
        {
            self.late = true;
            return;
        }
        self.built_at = now;
        self.late = false;
        self.asked = Some(want.clone());
        let snapshot = state.gallery_snapshot();
        let hidden = self
            .pending
            .as_ref()
            .map_or_else(BTreeSet::new, |p| p.hidden.clone());
        let built = want.clone();
        let ctx = ctx.clone();
        self.lists.send(Box::new(move || {
            let prefs = &built.prefs;
            let memories = prefs.on_this_day.then_some(prefs);
            let view = view::build(&snapshot, &built.filter, now, &hidden, memories);
            ctx.request_repaint();
            (built, view)
        }));
    }

    /// Shows the list made from `built`, unless what is wanted now differs by more than new
    /// arrivals: then it is thrown away.
    fn take(&mut self, want: &Built, built: Built, view: view::View) {
        if self.asked.as_ref() == Some(&built) {
            self.asked = None;
        }
        let useful = Built {
            revision: want.revision,
            ..built.clone()
        } == *want;
        if !useful {
            self.lists.free((built, view));
            return;
        }
        let old = std::mem::replace(&mut self.view, view);
        self.lists.free((built.clone(), old));
        // What a filter no longer offers is not filtered by.
        if self
            .filter
            .chat
            .as_ref()
            .is_some_and(|c| !self.view.chats.contains(c))
        {
            self.filter.chat = None;
        }
        // What is out of sight is not acted on.
        let positions = &self.view.positions;
        self.selection.retain(|k| positions.contains_key(k));
        self.grid.changed();
        self.built = Some(built);
    }

    /// Whether an item of the list on screen may still be drawn and acted on.
    fn alive(&self, state: &State, item: &GalleryItem) -> bool {
        !self.stale
            || (state.gallery_chat_shown(&item.conv)
                && state.gallery().holds(item)
                && !item.expired(crate::time_fmt::now().millis())
                && self
                    .pending
                    .as_ref()
                    .is_none_or(|p| !p.hidden.contains(&view::key(item))))
    }

    /// The count for the day's notification, once the worker has it; `today` is asked for once.
    pub(crate) fn count_memories(
        &mut self,
        ctx: &Context,
        state: &State,
        prefs: &GalleryPrefs,
        now: i64,
    ) -> Option<usize> {
        let account = state.account()?.user_id.clone();
        let today = day_number(now);
        if self.counted.as_ref() != Some(&(account.clone(), today)) {
            self.counted = Some((account.clone(), today));
            self.count = None;
            let (snapshot, prefs, ctx) = (state.gallery_snapshot(), prefs.clone(), ctx.clone());
            let whose = account.clone();
            self.counts.send(Box::new(move || {
                let filter = Filter::default();
                let none = BTreeSet::new();
                let view = view::build(&snapshot, &filter, now, &none, Some(&prefs));
                ctx.request_repaint();
                (whose, today, view.memories.len())
            }));
        }
        if let Some((whose, day, count)) = self.counts.poll()
            && whose == account
            && day == today
        {
            self.count = Some(count);
        }
        self.count
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        state: &State,
        prefs: &mut GalleryPrefs,
        cx: Cx,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        self.notifications = cx.notifications;
        self.refresh(ui.ctx(), state, prefs, cx.now);
        if let Some(e) = self.view.expires {
            let left = u64::try_from(e - cx.now).unwrap_or(0).min(60_000);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(left));
        }
        if self.late {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        let p = theme::palette(ui);
        egui::Frame::new().fill(p.page_bg).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            if self.similar.open {
                self.notice_bar(ui, state);
                self.undo_bar(ui);
                if let Some(groups) = self.similar.show(ui, state, &self.view, &mut out) {
                    self.dialog = Some(dialogs::Dialog::RemoveLookalikes(groups));
                }
                return;
            }
            // With large text the tools over the pictures can fill a small window: they then
            // scroll away with the page, and the pictures have a window of their own height.
            if crate::theme::text_scale() > 1.3 {
                let tall = ui.available_height();
                let scrolled = egui::ScrollArea::vertical()
                    .id_salt("gallery-page")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        self.tools(ui, state, prefs, cx, &mut out);
                        let size = egui::vec2(ui.available_width(), tall);
                        ui.allocate_ui(size, |ui| {
                            ui.set_min_size(size);
                            grid::show(self, ui, state, prefs, cx, &mut out);
                        });
                    });
                crate::components::scroll::finger_scroll(ui, &scrolled);
            } else {
                self.tools(ui, state, prefs, cx, &mut out);
                grid::show(self, ui, state, prefs, cx, &mut out);
            }
        });
        self.dialogs(ui.ctx(), state, prefs, &mut out);
        self.toast.show(ui.ctx(), "gallery");
        out
    }

    /// What stands over the pictures.
    fn tools(
        &mut self,
        ui: &mut Ui,
        state: &State,
        prefs: &mut GalleryPrefs,
        cx: Cx,
        out: &mut Vec<Action>,
    ) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(pad::L, pad::M))
            .show(ui, |ui| self.toolbar(ui, state, prefs, cx, out));
        if self.selecting {
            self.selection_keys(ui);
        }
        self.notice_bar(ui, state);
        self.undo_bar(ui);
    }

    fn selection_keys(&mut self, ui: &mut Ui) {
        if ui.ctx().text_edit_focused() {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            self.selection.clear();
            self.select(ui.ctx(), 0..self.view.items.len());
        }
    }

    /// A removal ended without removing all of `left`; `removed` is not known when the whole
    /// job failed.
    pub(crate) fn removal_failed(
        &mut self,
        account: &UserId,
        removed: Option<usize>,
        left: &[String],
    ) {
        let words = match removed {
            Some(removed) => tf(
                "gal.removed_partly",
                &[("n", &removed.to_string()), ("m", &left.len().to_string())],
            ),
            None => t("gal.remove_failed").to_owned(),
        };
        self.similar.restored(left);
        self.notice = Some((account.clone(), words));
    }

    fn notice_bar(&mut self, ui: &mut Ui, state: &State) {
        let account = state.account().map(|a| &a.user_id);
        let Some((_, words)) = self.notice.as_ref().filter(|n| account == Some(&n.0)) else {
            return;
        };
        let mut dismissed = false;
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(pad::L, 0))
            .show(ui, |ui| {
                crate::components::note::error(ui, words.as_str());
                dismissed = Button::text(t("common.dismiss")).show(ui).clicked();
            });
        if dismissed {
            self.notice = None;
        }
    }

    fn undo_bar(&mut self, ui: &mut Ui) {
        let Some(pending) = &self.pending else {
            return;
        };
        let p = theme::palette(ui);
        let words = match &pending.what {
            Action::DeleteForMe(picks) => tf("gal.deleting", &[("n", &picks.len().to_string())]),
            Action::RemoveCopies(urls) => tf("gal.removing", &[("n", &urls.len().to_string())]),
            Action::RemoveLookalikes(groups) => tf(
                "gal.removing",
                &[("n", &removed_by(groups).len().to_string())],
            ),
            _ => return,
        };
        ui.horizontal_wrapped(|ui| {
            ui.add_space(space::L);
            ui.label(RichText::new(words).color(p.text_secondary));
            if Button::text(t("list.undo")).show(ui).clicked() {
                self.undo = true;
                ui.ctx().request_repaint();
            }
        });
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        state: &State,
        prefs: &mut GalleryPrefs,
        cx: Cx,
        out: &mut Vec<Action>,
    ) {
        if self.selecting {
            self.selection_bar(ui, state, cx, out);
            return;
        }
        let p = theme::palette(ui);
        let narrow = ui.available_width() < NARROW;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t("gal.title"))
                    .font(theme::semibold(text::LARGE))
                    .color(p.text),
            );
            let count = if state.gallery().loading() || self.stale {
                t("gal.loading").to_owned()
            } else {
                tf("gal.count", &[("n", &self.view.items.len().to_string())])
            };
            ui.label(RichText::new(count).color(p.text_secondary));
        });
        if state.gallery().truncated() {
            ui.label(
                RichText::new(t("gal.truncated"))
                    .size(text::CAPTION)
                    .color(p.text_secondary),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if narrow {
                let active = self.show_filters || self.filter != Filter::default();
                let filters = Button::secondary(t("gal.filters")).show(ui);
                crate::components::named_choice(&filters, active, || t("gal.filters").to_owned());
                if filters.clicked() {
                    self.show_filters = !self.show_filters;
                }
            }
            let zoom = usize::from(prefs.zoom).min(view::ZOOMS.len() - 1);
            if !self.filter.is_list() {
                if IconButton::new("\u{2212}", t("gal.smaller"))
                    .enabled(zoom > 0)
                    .show(ui)
                    .clicked()
                {
                    prefs.zoom = u8::try_from(zoom.saturating_sub(1)).unwrap_or(0);
                }
                if IconButton::new(icons::PLUS, t("gal.larger"))
                    .enabled(zoom + 1 < view::ZOOMS.len())
                    .show(ui)
                    .clicked()
                {
                    prefs.zoom = u8::try_from(zoom + 1).unwrap_or(0);
                }
            }
            if Button::text(t("gal.select")).show(ui).clicked() {
                self.selecting = true;
            }
            if cx.copies && Button::text(t("gal.similar")).show(ui).clicked() {
                self.similar.open();
                out.push(Action::FindSimilar);
            }
            if cx.cloud && Button::text(t("rail.storage")).show(ui).clicked() {
                out.push(Action::CloudStorage);
            }
            if Button::text(t("gal.memories_options")).show(ui).clicked() {
                self.dialog = Some(dialogs::Dialog::Memories);
            }
        });
        if !narrow || self.show_filters {
            self.filters(ui, state);
        }
    }

    fn filters(&mut self, ui: &mut Ui, state: &State) {
        let width = if ui.available_width() < NARROW {
            ((ui.available_width() - space::M) / 2.0).floor()
        } else {
            160.0
        };
        ui.horizontal_wrapped(|ui| {
            let mut kinds = vec![(None, t("gal.all_kinds"))];
            kinds.extend(GalleryKind::ALL.map(|k| (Some(k), t(kind_key(k)))));
            if Dropdown::new("gal-kind", t("gal.kind")).width(width).show(
                ui,
                &kinds,
                &mut self.filter.kind,
            ) {
                self.grid.scroll_to_top();
            }
            let mut chats = vec![(None, t("gal.all_chats").to_owned())];
            chats.extend(
                view::by_name(&self.view.chats, |c| chat_name(state, c))
                    .into_iter()
                    .filter(|(c, _)| state.gallery_chat_shown(c))
                    .map(|(c, n)| (Some(c), n)),
            );
            if Dropdown::new("gal-chat", t("gal.chat")).width(width).show(
                ui,
                &chats,
                &mut self.filter.chat,
            ) {
                self.grid.scroll_to_top();
            }
            let mut senders = vec![(None, t("gal.all_senders").to_owned())];
            senders.extend(
                view::by_name(&self.view.senders, |u| sender_name(state, u))
                    .into_iter()
                    .filter(|_| !self.stale)
                    .map(|(u, n)| (Some(u), n)),
            );
            if Dropdown::new("gal-sender", t("gal.sender"))
                .width(width)
                .show(ui, &senders, &mut self.filter.sender)
            {
                self.grid.scroll_to_top();
            }
            let mut dates = vec![
                (When::Any, t("gal.any_time").to_owned()),
                (When::Days(7), t("gal.week").to_owned()),
                (When::Days(30), t("gal.month_past").to_owned()),
                (When::Days(365), t("gal.year_past").to_owned()),
            ];
            dates.extend(
                self.view
                    .years
                    .iter()
                    .rev()
                    .map(|y| (When::Year(*y), y.to_string())),
            );
            if Dropdown::new("gal-date", t("gal.date")).width(width).show(
                ui,
                &dates,
                &mut self.filter.when,
            ) {
                self.grid.scroll_to_top();
            }
        });
    }

    /// What is selected, in the order of the list.
    fn selected(&self, state: &State) -> Vec<&std::sync::Arc<GalleryItem>> {
        let mut at: Vec<usize> = self
            .selection
            .iter()
            .filter_map(|k| self.view.positions.get(k).copied())
            .collect();
        at.sort_unstable();
        at.into_iter()
            .filter_map(|at| self.view.items.get(at))
            .filter(|i| self.alive(state, i))
            .collect()
    }

    /// Adds these items of the list to the selection, up to [`MAX_SELECT`].
    fn select(&mut self, ctx: &Context, items: std::ops::Range<usize>) {
        let count = items.len();
        for item in self.view.items.iter().skip(items.start).take(count) {
            if self.selection.len() >= MAX_SELECT {
                self.too_many(ctx, MAX_SELECT);
                break;
            }
            self.selection.insert(view::key(item));
        }
    }

    fn selection_bar(&mut self, ui: &mut Ui, state: &State, cx: Cx, out: &mut Vec<Action>) {
        let p = theme::palette(ui);
        let picked = self.selected(state);
        let n = picked.len();
        let picks = messages(&picked);
        let saves = saves(state, &picked);
        let blocked = picked.iter().any(|i| state.sharing_blocked(&i.conv));
        let known = state.sharing_read() == Some(true);
        let urls: Vec<String> = copies_of(&picked);
        let single = (picks.len() == 1).then(|| picks[0].clone());
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            if IconButton::new(icons::X, t("gal.done")).show(ui).clicked() {
                self.stop_selecting();
            }
            if Button::text(t("gal.select_all")).show(ui).clicked() {
                self.selection.clear();
                self.select(&ctx, 0..self.view.items.len());
            }
            ui.label(
                RichText::new(tf("msg.selected_n", &[("n", &n.to_string())]))
                    .font(theme::semibold(text::BODY))
                    .color(p.text),
            );
        });
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("gal.save"))
                .enabled(!saves.is_empty())
                .show(ui)
                .clicked()
            {
                if saves.len() > MAX_SAVE {
                    self.too_many(&ctx, MAX_SAVE);
                } else {
                    out.push(Action::Save(saves));
                    self.stop_selecting();
                }
            }
            if Button::secondary(t("chat.forward"))
                .enabled(!picks.is_empty() && !blocked && known)
                .show(ui)
                .clicked()
            {
                if picks.len() > zalor_model::GALLERY_MAX_ACT {
                    self.too_many(&ctx, zalor_model::GALLERY_MAX_ACT);
                } else {
                    self.dialog = Some(dialogs::Dialog::forward(picks.clone()));
                }
            }
            if let Some((conv, msg)) = single
                && Button::secondary(t("gal.show_in_chat")).show(ui).clicked()
            {
                out.push(Action::Jump(conv, msg));
                self.stop_selecting();
            }
            if cx.copies
                && Button::secondary(t("gal.remove_copies"))
                    .enabled(!urls.is_empty())
                    .show(ui)
                    .clicked()
            {
                self.dialog = Some(dialogs::Dialog::RemoveCopies(urls));
            }
            if Button::danger(t("common.delete"))
                .enabled(!picks.is_empty())
                .show(ui)
                .clicked()
            {
                if picks.len() > zalor_model::GALLERY_MAX_ACT {
                    self.too_many(&ctx, zalor_model::GALLERY_MAX_ACT);
                } else {
                    self.dialog = Some(dialogs::Dialog::Delete(picks.clone()));
                }
            }
        });
        if blocked || !known {
            let why = if known {
                "gal.blocked"
            } else {
                "gal.sharing_unknown"
            };
            ui.label(
                RichText::new(t(why))
                    .size(text::CAPTION)
                    .color(p.text_secondary),
            );
        }
    }

    fn too_many(&mut self, ctx: &Context, max: usize) {
        let now = ctx.input(|i| i.time);
        self.toast
            .say(tf("gal.too_many", &[("n", &max.to_string())]), now);
        ctx.request_repaint();
    }

    /// Every item of the messages `picks`, to take out of sight while their deletion waits.
    fn parts_of(&self, picks: &[(ConvId, MsgId)]) -> BTreeSet<ItemKey> {
        picks
            .iter()
            .flat_map(|(c, m)| (0..=MAX_PARTS).map(move |part| (c.clone(), m.clone(), part)))
            .filter(|k| self.view.positions.contains_key(k))
            .collect()
    }
}

/// The messages of `picked`, each once.
fn messages(picked: &[&std::sync::Arc<GalleryItem>]) -> Vec<(ConvId, MsgId)> {
    let mut seen = BTreeSet::new();
    picked
        .iter()
        .map(|i| (i.conv.clone(), i.msg.clone()))
        .filter(|k| seen.insert(k.clone()))
        .collect()
}

/// What of `picked` may be saved: not links, and no photo or video of a chat that blocks it.
fn saves(state: &State, picked: &[&std::sync::Arc<GalleryItem>]) -> Vec<(String, String)> {
    picked
        .iter()
        .filter(|i| may_save(state, i))
        .map(|i| {
            (
                i.full.clone().unwrap_or_else(|| i.url.clone()),
                file_name(i),
            )
        })
        .collect()
}

pub(crate) fn may_save(state: &State, item: &GalleryItem) -> bool {
    match item.kind {
        GalleryKind::Link => false,
        GalleryKind::Photo | GalleryKind::Video => {
            state.sharing_read() == Some(true) && !state.sharing_blocked(&item.conv)
        }
        GalleryKind::File | GalleryKind::Voice => true,
    }
}

fn copies_of(picked: &[&std::sync::Arc<GalleryItem>]) -> Vec<String> {
    let mut urls: Vec<String> = picked
        .iter()
        .filter(|i| i.kind != GalleryKind::Link)
        .flat_map(|i| [Some(i.url.clone()), i.full.clone()])
        .flatten()
        .collect();
    urls.sort();
    urls.dedup();
    urls
}

fn file_name(item: &GalleryItem) -> String {
    let fallback = match item.kind {
        GalleryKind::Photo => "photo.jpg",
        GalleryKind::Video => "video.mp4",
        GalleryKind::Voice => "voice.m4a",
        GalleryKind::File | GalleryKind::Link => "file",
    };
    match item.kind {
        GalleryKind::File if !item.name.trim().is_empty() => item.name.clone(),
        _ => fallback.to_owned(),
    }
}

/// Every address the groups would remove.
fn removed_by(groups: &[CopyGroup]) -> Vec<String> {
    groups
        .iter()
        .flat_map(|g| g.remove.iter().cloned())
        .collect()
}

pub(crate) fn kind_key(kind: GalleryKind) -> &'static str {
    match kind {
        GalleryKind::Photo => "gal.photos",
        GalleryKind::Video => "gal.videos",
        GalleryKind::File => "gal.files",
        GalleryKind::Link => "gal.links",
        GalleryKind::Voice => "gal.voice",
    }
}

pub(crate) fn chat_name(state: &State, conv: &ConvId) -> String {
    state
        .conversation(conv)
        .map_or_else(|| "?".to_owned(), |c| c.name.clone())
}

pub(crate) fn sender_name(state: &State, user: &UserId) -> String {
    if state.account().is_some_and(|a| a.user_id == *user) {
        t("gal.me").to_owned()
    } else {
        state.display_name(user).to_owned()
    }
}

pub(crate) fn date_text(ts: Timestamp) -> String {
    time_fmt::local_date(ts).map_or_else(String::new, |d| crate::locale_fmt::date(&d))
}

/// How many pictures "On this day" has at `now`.
#[cfg(test)]
pub(crate) fn memories(state: &State, prefs: &GalleryPrefs, now: i64) -> usize {
    let filter = Filter::default();
    let snapshot = state.gallery_snapshot();
    view::build(&snapshot, &filter, now, &BTreeSet::new(), Some(prefs))
        .memories
        .len()
}

/// Days since 1970 on the local calendar.
pub(crate) fn day_number(now: i64) -> i64 {
    time_fmt::local_date(Timestamp(now)).map_or(0, |d| {
        i64::from(chrono::Datelike::num_days_from_ce(&d)) - 719_163
    })
}

#[cfg(test)]
mod finger_tests {
    use zalor_model::gallery::GalleryEvent;
    use zalor_model::{Account, ClientEvent, ConvId, Conversation, ConversationKind, UserId};

    use super::*;

    #[test]
    fn the_gallery_fits_a_finger() {
        let (commands, _kept) = std::sync::mpsc::channel();
        let model = crate::model::SharedModel::new(
            Box::new(commands),
            &crate::model::ModelOptions::default(),
        );
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("g"),
            ConversationKind::Group { member_count: 3 },
            "Gia đình",
        )]));
        core.state_mut().open_gallery();
        let items = (0..6)
            .map(|n| GalleryItem {
                conv: ConvId::new("g"),
                msg: MsgId::new(n.to_string()),
                part: 0,
                sender: UserId::new("me"),
                ts: zalor_model::Timestamp(1_700_000_000_000 + n),
                kind: zalor_model::gallery::GalleryKind::File,
                name: "Báo cáo quý 4.pdf".into(),
                url: format!("https://file.zdn.vn/{n}"),
                thumb: None,
                full: None,
                size: 3,
                ttl: 0,
            })
            .collect();
        core.apply(ClientEvent::Gallery(GalleryEvent::Loaded {
            index: Box::new(zalor_model::gallery::GalleryIndex::from_items(items)),
            truncated: false,
        }));
        let cx = Cx {
            now: 1_800_000_000_000,
            copies: true,
            notifications: true,
            cloud: true,
        };
        let picks = vec![(ConvId::new("g"), MsgId::new("1"))];
        for (what, dialog) in [
            ("gallery forward", dialogs::Dialog::forward(picks.clone())),
            ("gallery delete", dialogs::Dialog::Delete(picks)),
            (
                "gallery copies",
                dialogs::Dialog::RemoveCopies(vec!["https://file.zdn.vn/1".into()]),
            ),
            (
                "gallery lookalikes",
                dialogs::Dialog::RemoveLookalikes(Vec::new()),
            ),
            ("gallery memories", dialogs::Dialog::Memories),
        ] {
            let mut page = Gallery {
                dialog: Some(dialog),
                notifications: true,
                ..Gallery::default()
            };
            let mut prefs = GalleryPrefs::default();
            crate::responsive_tests::fits_a_finger(what, |ui| {
                page.dialogs(ui.ctx(), core.state(), &mut prefs, &mut Vec::new());
            });
        }
        for selecting in [false, true] {
            let mut page = Gallery {
                selecting,
                ..Gallery::default()
            };
            let mut prefs = GalleryPrefs::default();
            crate::responsive_tests::fits_a_finger("gallery", |ui| {
                page.show(ui, core.state(), &mut prefs, cx);
            });
        }
    }
}
