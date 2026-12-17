//! Recording a voice message from the composer.
//!
//! Zalo PC has no recorder (`isOffVoiceRecord: true`, `sendVoice` is never called), so the flow
//! is zalor's own and follows the mobile apps: the microphone button in the toolbar starts the
//! recording (a click, not a hold), the bar replaces the composer with a cancel button, a red
//! dot and the elapsed time, the level meter and a send button. There is no preview. See
//! `zalor_audio::record` for the limits and `zalo_client::api::voice` for the wire.

#![allow(clippy::cast_precision_loss, clippy::cast_sign_loss)]

use std::time::Instant;

use egui::{Color32, Pos2, Rect, Sense, Ui, Vec2};
use zalor_audio::{
    MAX_DURATION_MS, METER_BARS, Meter, RecordError, Recorded, Recorder, start_recording,
};
use zalor_model::ConvId;

use crate::i18n::{t, tf};

/// What the bar decided this frame.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Nothing yet: keep recording.
    Recording,
    /// Send this recording.
    Send(Recorded),
    /// Cancelled (the button, Escape), or too short to send.
    Dropped(Option<String>),
}

struct Active {
    conv: ConvId,
    recorder: Recorder,
    started: Instant,
}

/// The recording in progress, if any. One at a time, bound to the conversation it started in.
#[derive(Default)]
pub struct VoiceRecorder {
    active: Option<Active>,
}

/// The text for a microphone failure.
pub fn error_text(e: &RecordError) -> String {
    match e {
        RecordError::NoDevice => t("voice_rec.no_mic").to_owned(),
        RecordError::Denied(why) => tf("voice_rec.denied", &[("e", why)]),
        RecordError::Device(why) => tf("voice_rec.failed", &[("e", why)]),
        RecordError::TooShort => t("voice_rec.too_short").to_owned(),
        RecordError::Encode(why) => tf("voice_rec.encode_failed", &[("e", why)]),
    }
}

/// `m:ss` of `ms`.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

impl VoiceRecorder {
    /// Whether a recording is in progress for `conv`.
    pub fn is_active(&self, conv: &ConvId) -> bool {
        self.active.as_ref().is_some_and(|a| a.conv == *conv)
    }

    /// Whether a recording is in progress anywhere.
    pub fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    /// Opens the microphone picked in Settings > Calls (the default one when none, or when it
    /// is unplugged) and records for `conv`.
    pub fn start(&mut self, conv: &ConvId) -> Result<(), RecordError> {
        let mic = zalor_audio::devices::current().input;
        self.start_with(conv, start_recording(mic.as_deref())?);
        Ok(())
    }

    /// Records `recorder`'s capture for `conv` (tests feed it synthetic samples).
    pub fn start_with(&mut self, conv: &ConvId, recorder: Recorder) {
        self.active = Some(Active {
            conv: conv.clone(),
            recorder,
            started: Instant::now(),
        });
    }

    /// Drops the recording and releases the microphone.
    pub fn cancel(&mut self) {
        self.active = None;
    }

    /// Ends the recording and encodes it.
    fn finish(&mut self) -> Outcome {
        let Some(a) = self.active.take() else {
            return Outcome::Recording;
        };
        match a.recorder.capture.finish() {
            Ok(r) => Outcome::Send(r),
            Err(e) => Outcome::Dropped(Some(error_text(&e))),
        }
    }

    /// Draws the bar in place of the composer, 56 px tall.
    pub fn show(&mut self, ui: &mut Ui) -> Outcome {
        let Some(active) = &self.active else {
            return Outcome::Recording;
        };
        let meter = active.recorder.capture.snapshot();
        let elapsed = active.started.elapsed();
        let p = crate::theme::palette(ui);
        let mut cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let mut send = false;
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(10.0, 8.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut row;
        ui.spacing_mut().item_spacing.x = 8.0;
        if crate::widgets::icon_button_colored(
            ui,
            crate::icons::X,
            32.0,
            t("voice_rec.cancel"),
            true,
            false,
            None,
        )
        .clicked()
        {
            cancel = true;
        }
        let live = !meter.full && meter.error.is_none();
        // The dot blinks once a second while the microphone runs.
        let on = !live || elapsed.as_millis() % 1000 < 650;
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
        if on {
            ui.painter().circle_filled(dot.center(), 5.0, p.error);
        }
        ui.label(
            egui::RichText::new(clock(meter.duration_ms))
                .monospace()
                .color(p.text),
        );
        let send_w = 40.0;
        let width = (ui.available_width() - send_w - 8.0).max(40.0);
        if let Some(why) = &meter.error {
            ui.add_sized(
                [width, 24.0],
                egui::Label::new(
                    egui::RichText::new(tf("voice_rec.failed", &[("e", why)])).color(p.error),
                )
                .truncate(),
            );
        } else if meter.full {
            ui.add_sized(
                [width, 24.0],
                egui::Label::new(
                    egui::RichText::new(format!(
                        "{} ({})",
                        t("voice_rec.limit"),
                        clock(MAX_DURATION_MS)
                    ))
                    .color(p.text_secondary),
                ),
            );
        } else {
            let (bars, _) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::hover());
            paint_meter(ui, bars, &meter, p.primary);
        }
        if crate::widgets::icon_button_colored(
            ui,
            crate::icons::PAPER_PLANE_RIGHT,
            32.0,
            t("voice_rec.send"),
            true,
            false,
            Some(p.primary),
        )
        .clicked()
        {
            send = true;
        }
        if live {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        if cancel {
            self.cancel();
            return Outcome::Dropped(None);
        }
        if send {
            return self.finish();
        }
        Outcome::Recording
    }
}

/// The level bars, the newest at the right edge.
fn paint_meter(ui: &Ui, rect: Rect, meter: &Meter, color: Color32) {
    let slot = rect.width() / METER_BARS as f32;
    for (i, level) in meter.bars.iter().enumerate() {
        let h = (level * rect.height()).max(3.0);
        let x = rect.min.x + slot * (i as f32 + 0.5);
        ui.painter().line_segment(
            [
                Pos2::new(x, rect.center().y - h / 2.0),
                Pos2::new(x, rect.center().y + h / 2.0),
            ],
            egui::Stroke::new((slot * 0.55).clamp(1.5, 4.0), color),
        );
    }
}

#[cfg(test)]
mod tests {
    use zalor_audio::Capture;

    use super::*;

    fn recorder(ms: u64) -> Recorder {
        let capture = Capture::new(16_000);
        let n = (16 * ms) as usize;
        let tone: Vec<f32> = (0..n).map(|i| 0.5 * (i as f32 * 0.1).sin()).collect();
        capture.push(&tone, 1);
        Recorder::new(capture, Box::new(()))
    }

    fn conv() -> ConvId {
        ConvId::new("a")
    }

    #[test]
    fn the_clock_shows_minutes_and_seconds() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(7_999), "0:07");
        assert_eq!(clock(61_000), "1:01");
        assert_eq!(clock(MAX_DURATION_MS), "5:00");
    }

    #[test]
    fn a_recording_belongs_to_its_conversation() {
        let mut v = VoiceRecorder::default();
        assert!(!v.is_recording());
        v.start_with(&conv(), recorder(2000));
        assert!(v.is_active(&conv()));
        assert!(!v.is_active(&ConvId::new("b")));
        v.cancel();
        assert!(!v.is_recording());
    }

    #[test]
    fn finishing_encodes_an_mp3() {
        let mut v = VoiceRecorder::default();
        v.start_with(&conv(), recorder(2000));
        let Outcome::Send(r) = v.finish() else {
            panic!("not sent");
        };
        assert_eq!(r.duration_ms, 2000);
        assert!(!r.mp3.is_empty());
        assert!(!v.is_recording());
    }

    #[test]
    fn a_short_recording_is_dropped_with_a_reason() {
        let mut v = VoiceRecorder::default();
        v.start_with(&conv(), recorder(300));
        assert_eq!(
            v.finish(),
            Outcome::Dropped(Some(t("voice_rec.too_short").to_owned()))
        );
    }

    #[test]
    fn microphone_errors_have_texts() {
        assert_eq!(error_text(&RecordError::NoDevice), t("voice_rec.no_mic"));
        assert!(error_text(&RecordError::Denied("busy".into())).contains("busy"));
        assert!(error_text(&RecordError::Device("gone".into())).contains("gone"));
    }

    #[test]
    fn the_bar_draws_while_recording() {
        let mut v = VoiceRecorder::default();
        v.start_with(&conv(), recorder(2000));
        let ctx = egui::Context::default();
        let mut outcome = Outcome::Recording;
        crate::theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            outcome = v.show(ui);
        });
        out.textures_delta.clear();
        assert_eq!(outcome, Outcome::Recording);
        assert!(v.is_active(&conv()));
    }
}
