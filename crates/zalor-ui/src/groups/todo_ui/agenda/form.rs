//! The dialog of one reminder of the account's own.

use egui::{Context, Ui};
use zalor_model::planner::{Every, MAX_TITLE, Own};
use zalor_model::{AgendaUndo, Timestamp};

use crate::components::dialog::{Choice, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::text_field::TextField;
use crate::group_tools::time::{Quick, TimeInput};
use crate::i18n::t;
use crate::model::ModelCore;
use crate::tokens::space;
use crate::{modal, time_fmt};

pub(super) fn repeat_label(every: Every) -> &'static str {
    match every {
        Every::Once => t("agenda.repeat.once"),
        Every::Daily => t("agenda.repeat.daily"),
        Every::Weekly => t("agenda.repeat.weekly"),
        Every::Monthly => t("agenda.repeat.monthly"),
        Every::Yearly => t("agenda.repeat.yearly"),
        Every::LunarMonthly => t("agenda.repeat.lunar_monthly"),
        Every::LunarYearly => t("agenda.repeat.lunar_yearly"),
    }
}

pub(super) fn repeats() -> [(Every, &'static str); 7] {
    Every::ALL.map(|e| (e, repeat_label(e)))
}

pub(super) struct Form {
    /// The reminder being edited.
    id: Option<u64>,
    title: String,
    time: TimeInput,
    every: Every,
    error: Option<&'static str>,
}

pub(super) enum Outcome {
    Open,
    Closed,
    Saved(Option<AgendaUndo>),
}

impl Form {
    pub(super) fn new(now: Timestamp) -> Self {
        Self {
            id: None,
            title: String::new(),
            time: TimeInput::at(Timestamp(now.millis() + 3_600_000), Quick::Other),
            every: Every::Once,
            error: None,
        }
    }

    pub(super) fn edit(own: &Own) -> Self {
        Self {
            id: Some(own.id),
            title: own.title.clone(),
            time: TimeInput::at(Timestamp(own.at), Quick::Other),
            every: own.every,
            error: None,
        }
    }

    fn body(ui: &mut Ui, form: &mut Self) {
        TextField::new("agenda-title", &mut form.title)
            .hint(t("agenda.title"))
            .char_limit(MAX_TITLE)
            .show(ui);
        ui.add_space(space::M);
        form.time.show(ui, "agenda-time");
        ui.add_space(space::M);
        Dropdown::new("agenda-repeat", t("agenda.repeat")).show(ui, &repeats(), &mut form.every);
        if let Some(error) = form.error {
            let color = crate::theme::palette(ui).error;
            ui.label(egui::RichText::new(error).small().color(color));
        }
    }

    /// Saves, or says what is missing.
    fn save(&mut self, core: &mut ModelCore) -> Option<Option<AgendaUndo>> {
        let now = time_fmt::now();
        if self.title.trim().is_empty() {
            self.error = Some(t("agenda.need_title"));
            return None;
        }
        let old = self.id.and_then(|id| core.state().own_reminder(id));
        // An untouched time keeps its seconds, and may be in the past.
        let unchanged = old
            .map(|o| o.at)
            .filter(|at| TimeInput::at(Timestamp(*at), Quick::Other) == self.time);
        let typed = self.time.resolve(now).filter(|a| *a > now);
        let Some(at) = unchanged.or(typed.map(Timestamp::millis)) else {
            self.error = Some(t("agenda.need_time"));
            return None;
        };
        let offset = old
            .filter(|_| unchanged.is_some())
            .map_or_else(|| time_fmt::offset_at(at), |o| o.offset);
        let state = core.state_mut();
        let saved = match self.id {
            Some(id) => state
                .edit_reminder(id, &self.title, at, offset, self.every, now)
                .map(Some),
            None => {
                let own = Own {
                    title: self.title.clone(),
                    at,
                    offset,
                    every: self.every,
                    ..Own::default()
                };
                state.add_reminder(own, now).map(|_| None)
            }
        };
        core.reschedule();
        saved
    }

    pub(super) fn show(&mut self, ctx: &Context, core: &mut ModelCore) -> Outcome {
        let title = if self.id.is_some() {
            t("agenda.edit_reminder")
        } else {
            t("agenda.new")
        };
        let (pressed, closed) = modal::show_form(
            ctx,
            "zalor-agenda",
            title,
            440.0,
            true,
            self,
            |ui, form| Self::body(ui, form),
            |ui, _| Footer::new(t("common.save")).show(ui),
        );
        match pressed {
            Some(Choice::Confirm) => self.save(core).map_or(Outcome::Open, Outcome::Saved),
            Some(Choice::Cancel) => Outcome::Closed,
            None if closed => Outcome::Closed,
            None => Outcome::Open,
        }
    }
}
