//! Android: what zalor does when it is not looked at, and what the phone is sparing right now.
//! Only facts of this build: change the words with the behaviour (docs/android-build.md).

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use egui::Ui;

use crate::i18n::{t, tf};

/// What Android says about saving, as far as it could be asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "four switches of the phone")]
pub struct PowerState {
    pub power_saver: bool,
    /// Data saver holds back what is not on screen.
    pub data_saver: bool,
    pub metered: bool,
    /// The user let zalor off Android's battery optimisation.
    pub unrestricted: bool,
}

static READER: OnceLock<fn() -> Option<PowerState>> = OnceLock::new();

/// Called once by the Android app; without it the page shows no present state.
pub fn set_power_reader(read: fn() -> Option<PowerState>) {
    let _ = READER.set(read);
}

/// How long an answer is shown before Android is asked again.
const FRESH: Duration = Duration::from_secs(5);

fn now() -> Option<PowerState> {
    static LAST: Mutex<Option<(Instant, Option<PowerState>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    match *last {
        Some((at, state)) if at.elapsed() < FRESH => state,
        _ => {
            let state = READER.get().and_then(|read| read());
            *last = Some((Instant::now(), state));
            state
        }
    }
}

/// The lines under the background delivery switch.
pub(crate) fn show(ui: &mut Ui, background: bool) {
    lines(ui, background, now());
}

fn lines(ui: &mut Ui, background: bool, state: Option<PowerState>) {
    let pal = crate::theme::palette(ui);
    let line = |ui: &mut Ui, text: &str| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(text)
                    .font(crate::theme::regular(crate::tokens::text::SMALL))
                    .color(pal.text_secondary),
            )
            .wrap(),
        );
    };
    ui.add_space(crate::tokens::space::M);
    ui.label(t("battery.title"));
    line(ui, t("battery.on_screen"));
    line(
        ui,
        t(if background {
            "battery.background_on"
        } else {
            "battery.background_off"
        }),
    );
    line(ui, t("battery.call"));
    line(ui, t("battery.voice"));
    let Some(state) = state else { return };
    let on = |on: bool| t(if on { "battery.on" } else { "battery.off" });
    ui.add_space(crate::tokens::space::S);
    line(
        ui,
        &tf("battery.power_saver", &[("state", on(state.power_saver))]),
    );
    line(
        ui,
        &tf("battery.data_saver", &[("state", on(state.data_saver))]),
    );
    line(
        ui,
        t(if state.metered {
            "battery.metered"
        } else {
            "battery.unmetered"
        }),
    );
    line(
        ui,
        t(if state.unrestricted {
            "battery.unrestricted"
        } else {
            "battery.optimised"
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_fits_a_small_phone_in_both_languages() {
        let all = PowerState {
            power_saver: true,
            data_saver: false,
            metered: true,
            unrestricted: false,
        };
        crate::ui_tests::snapshot_tests::look_at("battery", &|_, _| Vec::new(), &mut |ui| {
            lines(ui, true, Some(all));
        });
        for lang in [crate::i18n::Lang::En, crate::i18n::Lang::Vi] {
            crate::i18n::with_lang(lang, || {
                let ctx = egui::Context::default();
                crate::theme::apply(&ctx);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 568.0),
                    )),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    lines(ui, false, Some(all));
                    assert!(ui.min_rect().right() <= 320.0);
                })
                .textures_delta
                .clear();
            });
        }
    }
}
