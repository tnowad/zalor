//! The "Catch up" page, in the chat list's place: what is new, in order of importance
//! ([`zalor_model::State::catch_up`]), who waits for an answer, and the page's own choices.
//! Everything is worked out on this device; nothing here asks anyone.

mod options;
mod rows;

use egui::{Context, RichText, ScrollArea, Ui};
use zalor_model::{CatchUpItem, ConvId, MsgId, State, Timestamp, UserId, WaitingList, waiting_key};

use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::scroll::finger_scroll;
use crate::components::{section, tabs};
use crate::i18n::t;
use crate::model::ModelCore;
use crate::mute::MuteList;
use crate::tokens::{space, text};
use crate::{icons, theme, time_fmt};

/// How long "Undo" stays; only then is anything told to the server.
pub(crate) const UNDO_SECONDS: f64 = 5.0;
/// Lines drawn at first, and added by "Show more".
const PAGE: usize = 60;
/// A page of more lines or chats than this is made again at most once a second while messages come in.
const LONG: usize = 500;

/// What the user wants to go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CatchUpAction {
    Back,
    Open(ConvId, Option<MsgId>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    New,
    Waiting,
    Options,
}

/// A line marked as handled that can still be taken back.
struct Held {
    key: String,
    before: Option<i64>,
    /// The chat to read once the time is up.
    read: Option<(ConvId, i64)>,
    due: f64,
    /// Whose it is: another account never sends it.
    account: UserId,
}

/// What the lines were made for.
type Made = (u64, u64, u64, i64);

#[derive(Default)]
pub(crate) struct CatchUpPage {
    pub(crate) tab: Tab,
    shown: usize,
    held: Vec<Held>,
    /// The page was on screen in the last frame.
    open: bool,
    lines: Option<(Made, Vec<CatchUpItem>, WaitingList)>,
    /// The mutes the lines were made with.
    mutes: MuteList,
    /// Making them takes long enough to be spaced out.
    long: bool,
    /// When the lines were last made, on the window's clock.
    made_at: f64,
    /// The summary time as it is being typed.
    time: Option<String>,
}

/// The chats whose mute holds at `now`, as the page asks.
fn muted_at(mutes: &MuteList, now: Timestamp) -> impl Fn(&ConvId) -> bool + '_ {
    move |conv| mutes.is_muted(conv.as_str(), now.millis())
}

pub(crate) fn utc_offset_s() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

impl CatchUpPage {
    fn refresh(&mut self, ctx: &Context, state: &State, mutes: &MuteList, now: Timestamp) {
        let made = (
            state.changes(),
            state.data_epoch(),
            state.group_tools().rev(),
            now.millis() / 60_000,
        );
        let time = ctx.input(|i| i.time);
        let outdated = self.lines.as_ref().is_none_or(|l| l.0 != made) || self.mutes != *mutes;
        let wait = self.made_at + 1.0 - time;
        if outdated && wait > 0.0 && self.long {
            // What was marked or hidden meanwhile is left out when the lines are drawn.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.min(1.0)));
        } else if outdated {
            self.made_at = time;
            let quiet = muted_at(mutes, now);
            let items = state.catch_up(now, utc_offset_s(), &quiet);
            let waiting = state.waiting(now, &quiet);
            self.long = items.len() > LONG || state.conversations().count() > LONG;
            self.mutes.clone_from(mutes);
            self.lines = Some((made, items, waiting));
        }
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        core: &mut ModelCore,
        mutes: &MuteList,
    ) -> Option<CatchUpAction> {
        let now = time_fmt::now();
        self.refresh(ui.ctx(), core.state(), mutes, now);
        self.shown = self.shown.max(PAGE);
        let mut action = None;
        let mut marks = Vec::new();
        let p = theme::palette(ui);
        ui.add_space(space::XXS);
        ui.horizontal(|ui| {
            if IconButton::new(icons::CARET_LEFT, t("catchup.back"))
                .show(ui)
                .clicked()
            {
                action = Some(CatchUpAction::Back);
            }
            ui.label(
                RichText::new(t("catchup.title"))
                    .font(theme::semibold(text::TITLE))
                    .color(p.text),
            );
        });
        tabs::show(
            ui,
            "zalor-catchup-tabs",
            &[
                (Tab::New, t("catchup.tab_new")),
                (Tab::Waiting, t("catchup.tab_waiting")),
                (Tab::Options, t("catchup.tab_options")),
            ],
            &mut self.tab,
        );
        ui.add_space(space::S);
        if !self.held.is_empty() {
            ui.horizontal_wrapped(|ui| {
                let said = if self.held.iter().any(|h| h.read.is_some()) {
                    "catchup.marked"
                } else {
                    "catchup.dismissed"
                };
                ui.label(RichText::new(t(said)).color(p.text_secondary));
                if Button::text(t("list.undo")).show(ui).clicked() {
                    self.undo(core);
                }
            });
        }
        let scroll = ScrollArea::vertical()
            .id_salt(("zalor-catchup", self.tab as u8))
            .auto_shrink(false)
            .show(ui, |ui| match self.tab {
                Tab::New => self.new_tab(ui, core.state(), now, &mut action, &mut marks),
                Tab::Waiting => self.waiting_tab(ui, core, now, &mut action),
                Tab::Options => options::show(ui, core, &mut self.time),
            });
        finger_scroll(ui, &scroll);
        if !marks.is_empty() {
            let due = ui.input(|i| i.time) + UNDO_SECONDS;
            self.mark(core, marks, due);
            ui.ctx().request_repaint();
        }
        action
    }

    fn new_tab(
        &mut self,
        ui: &mut Ui,
        state: &State,
        now: Timestamp,
        action: &mut Option<CatchUpAction>,
        marks: &mut Vec<CatchUpItem>,
    ) {
        let Some((_, items, _)) = &self.lines else {
            return;
        };
        // What became hidden since the lines were made is left out at once.
        let visible = |i: &CatchUpItem| {
            !state.catch_up_data().handled(&i.key, i.stamp)
                && i.conv.as_ref().is_none_or(|c| !state.is_hidden(c))
        };
        if !items.iter().any(visible) {
            EmptyState::new(t("catchup.empty"))
                .detail(t("catchup.empty_detail"))
                .icon(icons::CHECKS)
                .show(ui);
            return;
        }
        let p = theme::palette(ui);
        ui.label(
            RichText::new(t(if state.catch_up_data().send_seen {
                "catchup.note_seen"
            } else {
                "catchup.note_quiet"
            }))
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
        );
        if Button::text(t("catchup.mark_all")).show(ui).clicked() {
            marks.extend(items.iter().filter(|i| visible(i)).cloned());
        }
        for item in items.iter().filter(|i| visible(i)).take(self.shown) {
            rows::item(ui, state, item, now, action, marks);
        }
        if items.len() > self.shown && Button::secondary(t("catchup.more")).show(ui).clicked() {
            self.shown += PAGE;
        }
    }

    fn waiting_tab(
        &mut self,
        ui: &mut Ui,
        core: &mut ModelCore,
        now: Timestamp,
        action: &mut Option<CatchUpAction>,
    ) {
        let Some((_, _, waiting)) = &self.lines else {
            return;
        };
        if waiting.mine.is_empty() && waiting.theirs.is_empty() {
            EmptyState::new(t("catchup.none_waiting"))
                .icon(icons::CHECKS)
                .show(ui);
            return;
        }
        let mut dismissed = None;
        let state = core.state();
        for (title, list) in [
            ("catchup.waiting_mine", &waiting.mine),
            ("catchup.waiting_theirs", &waiting.theirs),
        ] {
            let data = state.catch_up_data();
            let list = list.iter().filter(|w| {
                !state.is_hidden(&w.conv)
                    && !data.handled(&waiting_key(&w.conv), w.ts.millis())
                    && !state.is_set_aside(&w.conv)
            });
            if list.clone().next().is_none() {
                continue;
            }
            section::title(ui, t(title));
            for w in list.take(self.shown) {
                rows::waiting(ui, state, w, now, action, &mut dismissed);
            }
        }
        let more = waiting.mine.len().max(waiting.theirs.len()) > self.shown;
        if more && Button::secondary(t("catchup.more")).show(ui).clicked() {
            self.shown += PAGE;
        }
        if let Some((key, stamp)) = dismissed {
            let due = ui.input(|i| i.time) + UNDO_SECONDS;
            self.hold(core, key, stamp, None, due);
            ui.ctx().request_repaint();
        }
    }

    /// Takes `items` off the page. Their chats are read once "Undo" has passed.
    fn mark(&mut self, core: &mut ModelCore, items: Vec<CatchUpItem>, due: f64) {
        for item in items {
            let read = item
                .conv
                .filter(|_| item.why.is_of_messages())
                .map(|conv| (conv, item.stamp));
            self.hold(core, item.key, item.stamp, read, due);
        }
    }

    /// Marks the line `key` as handled, to be taken back until `due`.
    fn hold(
        &mut self,
        core: &mut ModelCore,
        key: String,
        stamp: i64,
        read: Option<(ConvId, i64)>,
        due: f64,
    ) {
        let Some(account) = core.state().account().map(|a| a.user_id.clone()) else {
            return;
        };
        let before = core.state_mut().mark_catch_up(&key, stamp);
        self.held.push(Held {
            key,
            before,
            read,
            due,
            account,
        });
    }

    pub(crate) fn undo(&mut self, core: &mut ModelCore) {
        for held in self.held.drain(..).rev() {
            if core
                .state()
                .account()
                .is_some_and(|a| a.user_id == held.account)
            {
                core.state_mut()
                    .restore_catch_up_mark(&held.key, held.before);
            }
        }
    }

    /// Reads the chats whose "Undo" time is over, and notes a visit once the page is left, by
    /// whatever way; call every frame with whether the page is open.
    pub(crate) fn drive(&mut self, ctx: &Context, core: &mut ModelCore, open: bool) {
        if std::mem::replace(&mut self.open, open) && !open {
            core.state_mut().visited_catch_up(time_fmt::now());
        }
        if self.held.is_empty() {
            return;
        }
        let now = ctx.input(|i| i.time);
        self.finish(core, |h| h.due <= now);
        if let Some(next) = self.held.iter().map(|h| h.due).min_by(f64::total_cmp) {
            let wait = std::time::Duration::from_secs_f64((next - now).clamp(0.0, UNDO_SECONDS));
            ctx.request_repaint_after(wait);
        }
    }

    /// Quitting, or leaving the page: what waits for "Undo" is done now.
    pub(crate) fn settle(&mut self, core: &mut ModelCore) {
        self.finish(core, |_| true);
    }

    fn finish(&mut self, core: &mut ModelCore, over: impl Fn(&Held) -> bool) {
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|h| over(h));
        self.held = keep;
        for held in done {
            let mine = core
                .state()
                .account()
                .is_some_and(|a| a.user_id == held.account);
            if let Some((conv, stamp)) = held.read.filter(|_| mine) {
                let commands = core.state_mut().read_from_catch_up(&conv, stamp);
                core.dispatch_all(commands);
            }
        }
    }
}
