//! The dialog for a call device that is missing or does not open
//! ([`zalor_model::CallProblem`]), as Zalo PC's `STR_CALL_NO_*` / `STR_CALL_CRASH` alerts.

use egui::{Context, RichText};
use zalor_model::CallProblem;

use crate::call_bar::{GREEN, filled};
use crate::i18n::t;
use crate::{modal, theme};

fn text(problem: CallProblem) -> &'static str {
    t(match problem {
        CallProblem::NoMicrophone => "call.no_mic",
        CallProblem::NoSpeaker => "call.no_speaker",
        CallProblem::NoMicrophoneNorSpeaker => "call.no_mic_speaker",
        CallProblem::NoCamera => "call.no_camera",
        CallProblem::DeviceFailed => "call.device_failed",
        CallProblem::MicrophoneDenied => "call.mic_denied",
        CallProblem::CameraDenied => "call.camera_denied",
    })
}

/// Draws the dialog. Returns whether the user closed it.
pub(crate) fn show(ctx: &Context, problem: CallProblem) -> bool {
    let (ok, closed) = modal::show(
        ctx,
        "zalor-call-problem",
        t("call.problem_title"),
        360.0,
        true,
        |ui| {
            let p = theme::palette(ui);
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(text(problem)).color(p.text));
                ui.add_space(16.0);
                let ok = ui.add(filled(t("call.problem_ok"), GREEN)).clicked();
                ui.add_space(16.0);
                ok
            })
            .inner
        },
    );
    ok || closed
}
