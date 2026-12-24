//! The maintenance popups (PC's `WARNING_MAINTENANCE_MODE`): a countdown in the last minute
//! before a planned upgrade, and a notice while it runs. Both can be closed (the local chats
//! stay readable); each is shown once per window. The banner is in [`crate::banners`].

use crate::components::button::Button;
use crate::tokens::{pad, space};
use egui::Context;
use zalor_model::maintenance::MaintenancePhase;
use zalor_model::{State, Timestamp};

use crate::i18n::{t, tf};
use crate::modal;
use crate::time_fmt::Duration;

/// How long before the start the countdown appears.
const COUNTDOWN_MS: i64 = 60_000;

#[derive(Default)]
pub struct MaintenanceUi {
    /// The window (start, end) whose countdown or notice was closed.
    closed_soon: Option<i64>,
    closed_underway: bool,
}

/// "Zalo will be back in about ...", or the plain unavailability line when the end is unknown.
fn back_text(end_ms: i64, now: Timestamp) -> String {
    let minutes = (end_ms - now.millis() + 59_999) / 60_000;
    if end_ms == 0 || minutes <= 0 {
        t("maintenance.unavailable").to_owned()
    } else if minutes >= 60 {
        tf(
            "maintenance.back_hours",
            &[("n", &((minutes + 30) / 60).to_string())],
        )
    } else {
        tf("maintenance.back_minutes", &[("n", &minutes.to_string())])
    }
}

impl MaintenanceUi {
    pub fn show(&mut self, ctx: &Context, state: &State, now: Timestamp) {
        let (title_text, lines) = match state.maintenance().phase(now) {
            None => {
                self.closed_underway = false;
                return;
            }
            Some(MaintenancePhase::Scheduled { start_ms, .. }) => {
                let left = start_ms - now.millis();
                // Wake when the countdown is due, then tick.
                let next = if left > COUNTDOWN_MS {
                    left - COUNTDOWN_MS
                } else {
                    1000
                };
                ctx.request_repaint_after(Duration::from_millis(
                    next.unsigned_abs().min(3_600_000),
                ));
                if left > COUNTDOWN_MS || self.closed_soon == Some(start_ms) {
                    return;
                }
                let seconds = ((left + 999) / 1000).to_string();
                (
                    "maintenance.title",
                    tf("maintenance.soon", &[("seconds", &seconds)]),
                )
            }
            Some(MaintenancePhase::Underway { end_ms }) => {
                if self.closed_underway {
                    return;
                }
                ctx.request_repaint_after(Duration::from_secs(30));
                ("maintenance.underway", back_text(end_ms, now))
            }
        };
        let (ok, closed) =
            modal::show(ctx, "zalor-maintenance", t(title_text), 360.0, true, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(pad::XL))
                    .show(ui, |ui| {
                        ui.label(&lines);
                        ui.add_space(space::L);
                        Button::primary(t("maintenance.ok")).show(ui).clicked()
                    })
                    .inner
            });
        if ok || closed {
            match state.maintenance().phase(now) {
                Some(MaintenancePhase::Scheduled { start_ms, .. }) => {
                    self.closed_soon = Some(start_ms);
                }
                _ => self.closed_underway = true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_is_rounded_to_hours_or_minutes() {
        let now = Timestamp::from_millis(0);
        assert_eq!(back_text(0, now), t("maintenance.unavailable"));
        assert_eq!(
            back_text(5 * 60_000, now),
            tf("maintenance.back_minutes", &[("n", "5")])
        );
        assert_eq!(
            back_text(2 * 3_600_000, now),
            tf("maintenance.back_hours", &[("n", "2")])
        );
    }
}
