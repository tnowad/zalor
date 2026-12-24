//! Important and urgent marks in the composer ([`zalor_model::urgency`]): the two entries of the
//! More menu (only where the server turned them on), the chip above the input while a mark is
//! armed, and the send.

use egui::Ui;
use zalor_model::{ConvId, Quote, RichText, State, Timestamp, Urgency, UrgencyRefused};

use super::ComposerOutput;
use crate::components::checkbox::Checkbox;
use crate::components::icon_button::IconButton;
use crate::i18n::{t, tf};
use crate::model::ModelCore;

fn label(mark: Urgency) -> &'static str {
    match mark {
        Urgency::Important => t("composer.important"),
        Urgency::Urgent => t("composer.urgent"),
    }
}

pub(super) fn menu(ui: &mut Ui, state: &State, conv: &ConvId, out: &mut Vec<ComposerOutput>) {
    if !state.may_mark(conv) {
        return;
    }
    ui.separator();
    let armed = state.armed_urgency(conv);
    for (mark, text) in [
        (Urgency::Important, t("composer.mark_important")),
        (Urgency::Urgent, t("composer.mark_urgent")),
    ] {
        let id = egui::Id::unique(("zalor-urgency", text));
        if Checkbox::new(id, armed == Some(mark), text)
            .show(ui)
            .clicked()
        {
            out.push(ComposerOutput::Urgency(Some(mark)));
        }
    }
}

pub(super) fn chip(ui: &mut Ui, state: &State, conv: &ConvId, out: &mut Vec<ComposerOutput>) {
    let Some(mark) = state.armed_urgency(conv) else {
        return;
    };
    let p = crate::theme::palette(ui);
    let tip = match mark {
        Urgency::Important => t("composer.important_tip"),
        Urgency::Urgent => t("composer.urgent_tip"),
    };
    crate::widgets::chip_inset().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(label(mark)).color(p.error).strong());
            ui.label(egui::RichText::new(tip).small().color(p.text_secondary));
            if IconButton::new(crate::icons::X, t("common.remove"))
                .size(24.0)
                .show(ui)
                .clicked()
            {
                out.push(ComposerOutput::Urgency(None));
            }
        });
    });
}

/// Sends with the armed mark. Returns whether the message went out that way, and the notice to
/// show when a limit dropped the mark.
pub(super) fn send(
    core: &mut ModelCore,
    conv: &ConvId,
    text: &RichText,
    quote: Option<&Quote>,
    now: Timestamp,
) -> (bool, Option<String>) {
    use chrono::Datelike as _;
    let day = crate::time_fmt::local_date(now).map_or(0, |d| i64::from(d.num_days_from_ce()));
    match core.state_mut().send_marked(conv, text, quote, now, day) {
        Ok(command) => {
            core.state_mut().close_link_preview(conv);
            core.dispatch_all(Some(command));
            (true, None)
        }
        Err(why) => (false, why.map(refusal)),
    }
}

fn refusal(why: UrgencyRefused) -> String {
    match why {
        UrgencyRefused::DailyLimit(_) => t("composer.mark_daily_limit").to_owned(),
        UrgencyRefused::TooSoon(ms) => tf(
            "composer.mark_too_soon",
            &[("minutes", &(ms / 60_000).to_string())],
        ),
    }
}
