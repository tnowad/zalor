//! The "Agenda" of the To-do section: everything with a date, today, this week or by month, with
//! the lunar date beside each day; a quick entry that understands dates in words; done, put off
//! and edit with undo; and calendar files. Nothing is asked of Zalo to show it
//! ([`zalor_model::planner`]).

mod files;
mod form;

use chrono::{Days, NaiveDate};
use egui::{RichText, Ui};
use zalor_model::contacts::Date;
use zalor_model::planner::civil;
use zalor_model::planner::lunar::{self, Holiday};
use zalor_model::planner::{Every, Own, phrase};
use zalor_model::{AgendaItem, AgendaRef, AgendaUndo, ConvId, State, Timestamp};

use super::{OpenChat, calendar};
use crate::components::button::Button;
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{menu_body, note, section, tabs, touch_rows};
use crate::group_tools::time::{from_local, when};
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::time_fmt;
use crate::tokens::{space, text};

/// How many lines a page of the list adds.
const PAGE: usize = 100;
/// How long a listing is kept before it is looked at again.
const FRESH_SECONDS: f64 = 1.0;
/// How long "Undo" is offered.
const UNDO_SECONDS: f64 = 10.0;
const HOUR: i64 = 3_600_000;

/// Which days are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Span {
    #[default]
    Today,
    Week,
    Month,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum KindFilter {
    #[default]
    All,
    Tasks,
    Reminders,
    Snoozed,
    Birthdays,
    Polls,
}

impl KindFilter {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Tasks,
        Self::Reminders,
        Self::Snoozed,
        Self::Birthdays,
        Self::Polls,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => t("agenda.kind.all"),
            Self::Tasks => t("agenda.kind.tasks"),
            Self::Reminders => t("agenda.kind.reminders"),
            Self::Snoozed => t("agenda.kind.snoozed"),
            Self::Birthdays => t("agenda.kind.birthdays"),
            Self::Polls => t("agenda.kind.polls"),
        }
    }

    fn admits(self, what: &AgendaRef) -> bool {
        match self {
            Self::All => true,
            Self::Tasks => matches!(what, AgendaRef::Task(_)),
            Self::Reminders => matches!(what, AgendaRef::Own(_) | AgendaRef::Chat { .. }),
            Self::Snoozed => matches!(what, AgendaRef::Snooze { .. }),
            Self::Birthdays => matches!(what, AgendaRef::Birthday(_)),
            Self::Polls => matches!(what, AgendaRef::Poll { .. }),
        }
    }
}

/// What becomes of reminders while zalor is not running, said plainly.
fn closed_note() -> &'static str {
    if cfg!(target_arch = "wasm32") {
        t("agenda.web")
    } else if cfg!(target_os = "android") {
        t("agenda.closed.android")
    } else {
        t("agenda.closed.desktop")
    }
}

/// What the agenda asks of the board around it.
#[derive(Default)]
pub(super) struct Asked {
    pub open: Option<OpenChat>,
    /// Edit this task.
    pub task: Option<String>,
    /// Show "Catch up": what arrived while away, which this page does not repeat.
    pub catch_up: bool,
}

/// What a row's buttons ask for.
enum Act {
    Done,
    Postpone(i64),
    Edit,
    Delete,
    Share,
}

/// The agenda's own state.
#[derive(Default)]
pub(crate) struct AgendaUi {
    pub(crate) span: Span,
    /// The chosen day of the month view.
    month: Option<NaiveDate>,
    kind: KindFilter,
    chat: Option<ConvId>,
    pub(crate) quick: String,
    repeat: Every,
    selected: Option<(AgendaRef, i64)>,
    form: Option<form::Form>,
    undo: Option<(AgendaUndo, &'static str, f64)>,
    files: files::Files,
    /// The listing, the days it is of and when it was made.
    listed: Option<(Listed, Vec<AgendaItem>)>,
    /// Lines shown beyond the first page.
    more: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct Listed {
    first: NaiveDate,
    days: u64,
    changes: u64,
    until: f64,
}

zalo_redact::redacted_debug!(struct AgendaUi { span, kind });

impl AgendaUi {
    /// Opens the dialog for a new reminder.
    pub(super) fn new_reminder(&mut self) {
        self.form = Some(form::Form::new(time_fmt::now()));
    }

    pub(super) fn show(&mut self, ui: &mut Ui, core: &mut ModelCore) -> Asked {
        let mut asked = Asked::default();
        let now = time_fmt::now();
        let today = calendar::today();
        self.files.poll(core);
        note::muted(ui, closed_note());
        self.quick_entry(ui, core, now);
        let spans = [
            (Span::Today, t("agenda.today")),
            (Span::Week, t("agenda.week")),
            (Span::Month, t("agenda.month")),
        ];
        tabs::show(ui, "agenda-span", &spans, &mut self.span);
        ui.add_space(space::S);
        let (first, days) = match self.span {
            Span::Today => (today, 1),
            Span::Week => (today, 7),
            Span::Month => {
                let chosen = *self.month.get_or_insert(today);
                let first = chrono::Datelike::with_day(&chosen, 1).unwrap_or(chosen);
                let next = first.checked_add_months(chrono::Months::new(1));
                let days = next.map_or(31, |n| (n - first).num_days());
                (first, u64::try_from(days).unwrap_or(31))
            }
        };
        let items = self.listing(ui, core.state(), first, days, now);
        self.filters(ui, core.state(), &items);
        let mut items: Vec<AgendaItem> = items
            .into_iter()
            .filter(|i| self.kind.admits(&i.what))
            .filter(|i| self.chat.is_none() || i.conv == self.chat)
            .collect();
        if self.span == Span::Month {
            let chosen = self.month.get_or_insert(today);
            let dates: Vec<NaiveDate> = items
                .iter()
                .filter_map(|i| time_fmt::local_date(Timestamp(i.at)))
                .collect();
            calendar::show(ui, chosen, |d| {
                Some(dates.iter().filter(|x| **x == d).count())
            });
            let chosen = *chosen;
            items.retain(|i| time_fmt::local_date(Timestamp(i.at)) == Some(chosen));
            ui.separator();
            day_heading(ui, chosen, today);
        }
        self.undo_bar(ui, core);
        if items.is_empty() {
            EmptyState::new(t("agenda.empty"))
                .detail(t("agenda.empty.detail"))
                .show(ui);
        }
        let mut heading = None;
        let mut act = None;
        let shown = PAGE + self.more;
        for item in items.iter().take(shown) {
            let date = time_fmt::local_date(Timestamp(item.at));
            if self.span != Span::Month && date != heading {
                heading = date;
                match date {
                    Some(d) if d < today => {
                        ui.add_space(space::S);
                        section::title(ui, t("agenda.overdue"));
                    }
                    Some(d) => day_heading(ui, d, today),
                    None => {}
                }
            }
            if let Some(a) = self.row(ui, core.state(), item, now, &mut asked) {
                act = Some((item.clone(), a));
            }
        }
        if items.len() > shown && Button::secondary(t("agenda.more")).show(ui).clicked() {
            self.more += PAGE;
        }
        if let Some((item, act)) = act {
            self.listed = None;
            self.act(ui, core, &item, &act, &mut asked);
        }
        ui.add_space(space::M);
        asked.catch_up = Button::text(t("catchup.title")).show(ui).clicked();
        self.files.buttons(ui, core);
        asked
    }

    /// The listing of the days, made anew when something changed or after a moment.
    fn listing(
        &mut self,
        ui: &Ui,
        state: &State,
        first: NaiveDate,
        days: u64,
        now: Timestamp,
    ) -> Vec<AgendaItem> {
        let time = ui.input(|i| i.time);
        let changes = state.change_count();
        if let Some((of, items)) = &self.listed
            && (of.first, of.days, of.changes) == (first, days, changes)
            && time < of.until
        {
            return items.clone();
        }
        let items = items(state, first, days, now);
        let until = time + FRESH_SECONDS;
        let of = Listed {
            first,
            days,
            changes,
            until,
        };
        self.listed = Some((of, items.clone()));
        items
    }

    /// The dialogs: drawn over everything, each frame.
    pub(super) fn dialogs(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if let Some(mut open) = self.form.take() {
            match open.show(ctx, core) {
                form::Outcome::Open => self.form = Some(open),
                form::Outcome::Closed => {}
                form::Outcome::Saved(undo) => {
                    if let Some(undo) = undo {
                        self.offer_undo(ctx, undo, t("agenda.saved"));
                    }
                }
            }
        }
    }

    fn offer_undo(&mut self, ctx: &egui::Context, undo: AgendaUndo, said: &'static str) {
        let until = ctx.input(|i| i.time) + UNDO_SECONDS;
        self.undo = Some((undo, said, until));
        ctx.request_repaint();
    }

    fn undo_bar(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let now = ui.input(|i| i.time);
        let Some((_, said, until)) = &self.undo else {
            return;
        };
        if now >= *until {
            self.undo = None;
            return;
        }
        let said = *said;
        let mut undo = false;
        ui.horizontal_wrapped(|ui| {
            touch_rows(ui);
            note::muted(ui, said);
            undo = Button::text(t("agenda.undo")).show(ui).clicked();
        });
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
        if undo && let Some((undo, ..)) = self.undo.take() {
            let commands = core.state_mut().agenda_undo(undo, time_fmt::now());
            core.dispatch_all(commands);
            core.reschedule();
        }
    }

    /// The field that takes "mai 3h chiều gọi mẹ", what it understood, and the repeat.
    fn quick_entry(&mut self, ui: &mut Ui, core: &mut ModelCore, now: Timestamp) {
        let response = TextField::new("agenda-quick", &mut self.quick)
            .hint(t("agenda.quick"))
            .style(FieldStyle::Filled)
            .char_limit(zalor_model::planner::MAX_TITLE)
            .show(ui);
        let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if self.quick.trim().is_empty() {
            ui.add_space(space::S);
            return;
        }
        let zone = &time_fmt::offset_at;
        let local = civil::to_local(now.millis(), zone);
        let Some(found) = phrase::quick_entry(&self.quick, local) else {
            note::muted(ui, t("agenda.quick.no_time"));
            ui.add_space(space::S);
            return;
        };
        if found.doubt == Some(phrase::Doubt::NoSuchDate) {
            note::error(ui, t("agenda.quick.no_date"));
            ui.add_space(space::S);
            return;
        }
        let mut at = civil::to_utc(found.when, zone);
        let half = found.doubt == Some(phrase::Doubt::HalfOfDay);
        // Enter does not choose between the morning and the afternoon.
        let mut add = entered && !half;
        if half {
            note::muted(ui, t("agenda.quick.half"));
        } else {
            note::muted(ui, describe_time(at));
        }
        ui.horizontal_wrapped(|ui| {
            touch_rows(ui);
            Dropdown::new("agenda-quick-repeat", t("agenda.repeat")).show(
                ui,
                &form::repeats(),
                &mut self.repeat,
            );
            let ready = !found.rest.is_empty();
            if ready && half {
                // Both readings, to choose between.
                let other = found.when.ms + 12 * HOUR;
                for ms in [found.when.ms, other] {
                    let choice = civil::to_utc(civil::Local { ms }, zone);
                    let words = when(Timestamp(choice));
                    if choice > now.millis() && Button::secondary(&words).show(ui).clicked() {
                        (at, add) = (choice, true);
                    }
                }
            } else if ready {
                add |= Button::primary(t("agenda.add")).show(ui).clicked();
            } else {
                note::muted(ui, t("agenda.quick.no_title"));
            }
        });
        if add && !found.rest.is_empty() {
            let own = Own {
                title: found.rest,
                at,
                offset: zone(at),
                every: self.repeat,
                ..Own::default()
            };
            if core.state_mut().add_reminder(own, now).is_some() {
                self.quick.clear();
                self.repeat = Every::Once;
                core.reschedule();
            }
        }
        ui.add_space(space::S);
    }

    /// The kind and chat filters.
    fn filters(&mut self, ui: &mut Ui, state: &State, items: &[AgendaItem]) {
        let mut chats: Vec<(Option<ConvId>, String)> = vec![(None, t("agenda.chat.all").into())];
        for conv in items.iter().filter_map(|i| i.conv.as_ref()) {
            if !chats.iter().any(|(c, _)| c.as_ref() == Some(conv)) {
                chats.push((Some(conv.clone()), chat_name(state, conv)));
            }
        }
        // A chat hidden since it was picked is not named any more.
        self.chat
            .take_if(|c| state.hidden_withheld() || state.is_hidden(c));
        // A chat picked before stays a choice although nothing of it is in this span.
        if let Some(conv) = &self.chat
            && !chats.iter().any(|(c, _)| c.as_ref() == Some(conv))
        {
            chats.push((Some(conv.clone()), chat_name(state, conv)));
        }
        ui.horizontal_wrapped(|ui| {
            touch_rows(ui);
            let kinds = KindFilter::ALL.map(|k| (k, k.label()));
            Dropdown::new("agenda-kind", t("agenda.kind")).show(ui, &kinds, &mut self.kind);
            Dropdown::new("agenda-chat", t("agenda.chat")).show(ui, &chats, &mut self.chat);
        });
        ui.add_space(space::S);
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        state: &State,
        item: &AgendaItem,
        now: Timestamp,
        asked: &mut Asked,
    ) -> Option<Act> {
        let key = (item.what.clone(), item.at);
        let selected = self.selected.as_ref() == Some(&key);
        let title = title_of(item);
        let mut parts = Vec::new();
        if !item.all_day {
            parts.push(time_fmt::clock(Timestamp(item.at)));
        }
        parts.push(kind_of(&item.what).to_owned());
        if item.done {
            parts.push(t("agenda.done_mark").to_owned());
        } else if item.at < now.millis() && !item.all_day {
            parts.push(t("agenda.late").to_owned());
        }
        if item.every != Every::Once {
            parts.push(form::repeat_label(item.every).to_owned());
        }
        if let Some(conv) = &item.conv {
            parts.push(chat_name(state, conv));
        }
        // The reference has no words to show in a debug id: hashed to a number.
        let mut key_hash = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&key, &mut key_hash);
        let id = egui::Id::unique(("agenda-row", std::hash::Hasher::finish(&key_hash)));
        let row = ListRow::new(id, &title)
            .subtitle(&parts.join(" · "))
            .selected(selected)
            .show(ui);
        if row.clicked() {
            self.selected = (!selected).then_some(key);
        }
        if !selected {
            return None;
        }
        let mut act = None;
        ui.horizontal_wrapped(|ui| {
            touch_rows(ui);
            let doable =
                !item.done && !matches!(item.what, AgendaRef::Poll { .. } | AgendaRef::Birthday(_));
            if doable && Button::primary(t("agenda.done")).show(ui).clicked() {
                act = Some(Act::Done);
            }
            if !item.done && item.movable {
                let later = Button::secondary(t("agenda.postpone")).show(ui);
                egui::Popup::menu(&later).show(|ui| {
                    menu_body(ui, |ui| {
                        for (label, ms) in [
                            (t("agenda.postpone.hour"), HOUR),
                            (t("agenda.postpone.day"), 24 * HOUR),
                            (t("agenda.postpone.week"), 7 * 24 * HOUR),
                        ] {
                            if Button::text(label).show(ui).clicked() {
                                // From now when it is already late.
                                let from = if ms == HOUR {
                                    item.at.max(now.millis())
                                } else {
                                    item.at
                                };
                                let mut to = from + ms;
                                while to <= now.millis() {
                                    to += ms;
                                }
                                act = Some(Act::Postpone(to));
                                ui.close();
                            }
                        }
                    });
                });
            }
            let editable = match &item.what {
                AgendaRef::Own(_) => true,
                AgendaRef::Task(_) => item.movable,
                _ => false,
            };
            if editable && Button::secondary(t("agenda.edit")).show(ui).clicked() {
                act = Some(Act::Edit);
            }
            let jump = if item.msg.is_some() {
                t("todo.btn.jump")
            } else {
                t("agenda.open_chat")
            };
            if let Some(conv) = &item.conv
                && Button::secondary(jump).show(ui).clicked()
            {
                asked.open = Some(OpenChat {
                    conv: conv.clone(),
                    msg: item.msg.clone(),
                });
            }
            if files::CAN_SHARE
                && !matches!(item.what, AgendaRef::Snooze { .. })
                && Button::secondary(t("agenda.share")).show(ui).clicked()
            {
                act = Some(Act::Share);
            }
            if matches!(item.what, AgendaRef::Own(_))
                && Button::danger(t("agenda.delete")).show(ui).clicked()
            {
                act = Some(Act::Delete);
            }
        });
        act
    }

    fn act(
        &mut self,
        ui: &Ui,
        core: &mut ModelCore,
        item: &AgendaItem,
        act: &Act,
        asked: &mut Asked,
    ) {
        let now = time_fmt::now();
        let done = match *act {
            Act::Done => core
                .state_mut()
                .agenda_done(&item.what, item.at, now)
                .map(|(undo, commands)| (undo, commands, t("agenda.marked_done"))),
            Act::Postpone(to) => core
                .state_mut()
                .agenda_postpone(&item.what, item.at, to, time_fmt::offset_at(to), now)
                .map(|(undo, commands)| (undo, commands, t("agenda.postponed"))),
            Act::Delete => match item.what {
                AgendaRef::Own(id) => core
                    .state_mut()
                    .delete_reminder(id)
                    .map(|undo| (undo, Vec::new(), t("agenda.deleted"))),
                _ => None,
            },
            Act::Edit => {
                match &item.what {
                    AgendaRef::Own(id) => {
                        self.form = core.state().own_reminder(*id).map(form::Form::edit);
                    }
                    AgendaRef::Task(id) => asked.task = Some(id.clone()),
                    _ => {}
                }
                None
            }
            Act::Share => {
                self.files.share(core.state(), item);
                None
            }
        };
        if let Some((undo, commands, said)) = done {
            self.selected = None;
            core.dispatch_all(commands);
            core.reschedule();
            self.offer_undo(ui.ctx(), undo, said);
        }
    }
}

/// The agenda of `days` days from `first`.
fn items(state: &State, first: NaiveDate, days: u64, now: Timestamp) -> Vec<AgendaItem> {
    let start = |d: NaiveDate| {
        d.and_hms_opt(0, 0, 0)
            .and_then(from_local)
            .map_or(now.millis(), Timestamp::millis)
    };
    let end = first.checked_add_days(Days::new(days)).unwrap_or(first);
    state.agenda(start(first), start(end), now.millis(), &time_fmt::offset_at)
}

fn chat_name(state: &State, conv: &ConvId) -> String {
    state
        .conversation(conv)
        .map_or_else(|| conv.to_string(), |c| c.name.clone())
}

fn title_of(item: &AgendaItem) -> String {
    match &item.what {
        AgendaRef::Birthday(_) => tf("agenda.birthday", &[("name", &item.title)]),
        _ if !item.title.is_empty() => item.title.clone(),
        AgendaRef::Snooze { msg: None, .. } => t("agenda.snoozed_chat").to_owned(),
        AgendaRef::Snooze { .. } => t("agenda.snoozed_message").to_owned(),
        _ => t("agenda.untitled").to_owned(),
    }
}

fn kind_of(what: &AgendaRef) -> &'static str {
    match what {
        AgendaRef::Task(_) => t("agenda.is.task"),
        AgendaRef::Own(_) => t("agenda.is.own"),
        AgendaRef::Chat { .. } => t("agenda.is.chat"),
        AgendaRef::Poll { .. } => t("agenda.is.poll"),
        AgendaRef::Snooze { .. } => t("agenda.is.snooze"),
        AgendaRef::Birthday(_) => t("agenda.is.birthday"),
    }
}

fn contacts_date(date: NaiveDate) -> Date {
    let day = chrono::NaiveDate::signed_duration_since(date, NaiveDate::default()).num_days();
    civil::date_of(day)
}

pub(super) fn holiday_name(holiday: Holiday) -> &'static str {
    match holiday {
        Holiday::Tet => t("lunar.tet"),
        Holiday::NewYearsEve => t("lunar.eve"),
        Holiday::FirstFullMoon => t("lunar.first_full_moon"),
        Holiday::HungKings => t("lunar.hung_kings"),
        Holiday::DoanNgo => t("lunar.doan_ngo"),
        Holiday::VuLan => t("lunar.vu_lan"),
        Holiday::MidAutumn => t("lunar.mid_autumn"),
        Holiday::KitchenGods => t("lunar.kitchen_gods"),
        Holiday::NewMoon => t("lunar.new_moon"),
        Holiday::FullMoon => t("lunar.full_moon"),
    }
}

/// The lunar date of a day as it is written beside it, and its holiday.
pub(super) fn lunar_words(date: NaiveDate) -> Option<(String, Option<&'static str>)> {
    let date = contacts_date(date);
    let l = lunar::to_lunar(date)?;
    let key = if l.leap {
        "lunar.date_leap"
    } else {
        "lunar.date"
    };
    let words = tf(
        key,
        &[("d", &l.day.to_string()), ("m", &l.month.to_string())],
    );
    Some((words, lunar::holiday(date).map(holiday_name)))
}

/// The lunar day for a calendar cell ("15", or "1/11" where a month starts) and whether the
/// day is a holiday.
pub(super) fn lunar_short(date: NaiveDate) -> Option<(String, bool)> {
    let date = contacts_date(date);
    let l = lunar::to_lunar(date)?;
    let words = if l.day == 1 {
        format!("{}/{}", l.day, l.month)
    } else {
        l.day.to_string()
    };
    Some((words, lunar::holiday(date).is_some()))
}

fn day_words(date: NaiveDate, today: NaiveDate) -> String {
    let mut words = time_fmt::day_label(date, today);
    if let Some((lunar, holiday)) = lunar_words(date) {
        words = format!("{words} · {lunar}");
        if let Some(holiday) = holiday {
            words = format!("{words} · {holiday}");
        }
    }
    words
}

fn day_heading(ui: &mut Ui, date: NaiveDate, today: NaiveDate) {
    ui.add_space(space::S);
    let p = crate::theme::palette(ui);
    let words = RichText::new(day_words(date, today))
        .font(crate::theme::semibold(text::SMALL))
        .color(p.text_secondary);
    ui.add(egui::Label::new(words).wrap());
}

/// "15:00 25/12/2026 · 17/11 lunar".
fn describe_time(at: i64) -> String {
    let words = when(Timestamp(at));
    match time_fmt::local_date(Timestamp(at)).and_then(lunar_words) {
        Some((lunar, _)) => format!("{words} · {lunar}"),
        None => words,
    }
}

#[cfg(test)]
mod tests;
