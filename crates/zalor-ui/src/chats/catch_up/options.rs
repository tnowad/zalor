//! The page's own choices: "seen", suggested chats and the daily summary.

use egui::{Id, Ui};

use crate::app_prefs::{format_minute, parse_minute};
use crate::components::button::Button;
use crate::components::switch::Switch;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::model::ModelCore;

/// The time offered when the summary is switched on.
const DEFAULT_MINUTE: u16 = 18 * 60;

fn switch(ui: &mut Ui, id: &str, on: bool, label: &str, hint: &str) -> bool {
    Switch::new(Id::unique(("catchup-option", id)), on)
        .show_row(ui, label, Some(hint))
        .clicked()
}

pub(super) fn show(ui: &mut Ui, core: &mut ModelCore, time: &mut Option<String>) {
    let data = core.state().catch_up_data();
    let (seen, suggest, summary) = (data.send_seen, !data.suggestions_off, data.summary_minute);
    let has_used = !data.used.is_empty();
    if switch(
        ui,
        "seen",
        seen,
        t("catchup.send_seen"),
        t("catchup.send_seen_hint"),
    ) {
        core.state_mut().set_send_seen_on_catch_up(!seen);
    }
    if switch(
        ui,
        "suggest",
        suggest,
        t("catchup.suggestions"),
        t("catchup.suggestions_hint"),
    ) {
        core.state_mut().set_suggestions(!suggest);
    }
    if Button::secondary(t("catchup.clear_suggestions"))
        .enabled(has_used)
        .show(ui)
        .clicked()
    {
        core.state_mut().clear_suggestions();
    }
    if switch(
        ui,
        "summary",
        summary.is_some(),
        t("catchup.summary"),
        t("catchup.summary_hint"),
    ) {
        set_summary(core, summary.is_none().then_some(DEFAULT_MINUTE));
        *time = None;
    }
    if let Some(minute) = summary {
        let typed = time.get_or_insert_with(|| format_minute(minute));
        let field = TextField::new("zalor-catchup-time", typed)
            .name(t("catchup.summary_time"))
            .hint(t("catchup.summary_time"))
            .char_limit(5)
            .width(96.0)
            .show(ui);
        if field.lost_focus() {
            if let Some(new) = parse_minute(typed)
                && new != minute
            {
                set_summary(core, Some(new));
            }
            *time = None;
        }
    }
}

/// Sets the time; one that has passed today counts from tomorrow.
fn set_summary(core: &mut ModelCore, minute: Option<u16>) {
    let (day, now) = crate::catch_up_notice::local_now();
    let given = if minute.is_some_and(|m| m <= now) {
        day
    } else {
        day - 1
    };
    core.state_mut().set_daily_summary(minute, given);
    core.reschedule();
}
