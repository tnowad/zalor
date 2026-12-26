//! Recording a voice message from the composer.
//!
//! Zalo PC has no recorder (`isOffVoiceRecord: true`, `sendVoice` is never called), so the flow
//! is zalor's own and follows the mobile apps: the microphone button in the toolbar starts the
//! recording (a click, not a hold), the bar replaces the composer with a cancel button, a red
//! dot and the elapsed time, the level meter, a stop button and a send button. Stop ends the
//! recording without sending: the bar then plays it back, and it is sent or thrown away (as
//! the mobile apps' preview). See `zalor_audio::record` for the limits and
//! `zalo_client::api::voice` for the wire.

#![allow(clippy::cast_precision_loss, clippy::cast_sign_loss)]

use crate::tokens::radius;
use std::time::Instant;

use egui::{Color32, Pos2, Rect, Sense, Ui, Vec2};
use zalor_audio::{
    MAX_DURATION_MS, METER_BARS, Meter, Output, Player, RecordError, Recorded, Recorder, decode,
    default_output, start_recording,
};
use zalor_model::ConvId;

use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::icon_button::IconButton;
use crate::i18n::{t, tf};
use crate::input_mode;
use crate::tokens::{size, space};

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

/// A finished recording being listened to before it is sent.
struct Preview {
    conv: ConvId,
    recorded: Recorded,
    /// `None` when the recording cannot be played back (it can still be sent).
    player: Option<Player>,
}

/// The recording in progress or being previewed, if any. One at a time, bound to the
/// conversation it started in.
#[derive(Default)]
pub struct VoiceRecorder {
    active: Option<Active>,
    preview: Option<Preview>,
    /// Back asked to leave: "discard the recording?" is open.
    confirming: bool,
}

/// The text for a microphone failure.
pub fn error_text(e: &RecordError) -> String {
    match e {
        // There is no message about silence alone; this one says to check and try again.
        RecordError::NoDevice | RecordError::Silent => t("voice_rec.no_mic").to_owned(),
        RecordError::Denied(why) => tf("voice_rec.denied", &[("e", why)]),
        RecordError::Device(why) => tf("voice_rec.failed", &[("e", why)]),
        RecordError::TooShort => t("voice_rec.too_short").to_owned(),
        RecordError::Encode(why) => tf("voice_rec.encode_failed", &[("e", why)]),
        RecordError::AskingPermission => t("voice_rec.allow_mic").to_owned(),
        RecordError::NoPermission => t("voice_rec.no_permission").to_owned(),
    }
}

/// `m:ss` of `ms`.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

impl VoiceRecorder {
    /// Whether a recording (in progress or previewed) belongs to `conv`.
    pub fn is_active(&self, conv: &ConvId) -> bool {
        self.active.as_ref().is_some_and(|a| a.conv == *conv)
            || self.preview.as_ref().is_some_and(|p| p.conv == *conv)
    }

    /// Whether there is a recording (in progress or previewed) anywhere.
    pub fn is_recording(&self) -> bool {
        self.active.is_some() || self.preview.is_some()
    }

    /// Whether the microphone is on.
    pub fn is_live(&self) -> bool {
        self.active.is_some()
    }

    /// Whether "discard the recording?" is open.
    pub fn is_asking(&self) -> bool {
        self.confirming
    }

    /// Releases the microphone where the user cannot be asked: what was recorded is kept to
    /// listen to, send or discard. Too short a recording is dropped, and a preview that is
    /// playing stops.
    pub fn hold(&mut self) {
        self.confirming = false;
        if self.active.is_some() {
            let _ = self.stop(default_output());
        } else if let Some(player) = self.preview.as_mut().and_then(|p| p.player.as_mut()) {
            player.pause();
        }
    }

    /// Whether a kept recording is being listened to.
    pub fn preview_playing(&self) -> bool {
        let player = self.preview.as_ref().and_then(|p| p.player.as_ref());
        player.is_some_and(Player::is_playing)
    }

    /// Whether the microphone is on, a preview is playing or "discard?" is open: what
    /// [`Self::hold`] ends.
    pub fn needs_the_bar(&self) -> bool {
        self.active.is_some() || self.confirming || self.preview_playing()
    }

    /// Opens the microphone picked in Settings > Calls (the default one when none, or when it
    /// is unplugged) and records for `conv`.
    pub fn start(&mut self, conv: &ConvId) -> Result<(), RecordError> {
        let mic = zalor_audio::devices::current().input;
        self.start_with(conv, start_recording(mic.as_deref())?);
        Ok(())
    }

    /// Records `recorder`'s capture for `conv` (tests feed it synthetic samples). A recording
    /// kept from before is dropped: there is one at a time.
    pub fn start_with(&mut self, conv: &ConvId, recorder: Recorder) {
        self.preview = None;
        self.confirming = false;
        self.active = Some(Active {
            conv: conv.clone(),
            recorder,
            started: Instant::now(),
        });
    }

    /// Drops the recording and releases the microphone.
    pub fn cancel(&mut self) {
        if let Some(a) = self.active.take() {
            a.recorder.capture.log_end("cancelled");
        }
        self.preview = None;
        self.confirming = false;
    }

    /// Asks before discarding the recording (Back).
    pub fn ask_discard(&mut self) {
        self.confirming = true;
    }

    /// Ends the recording and keeps it to listen to, playing through `output`.
    fn stop(&mut self, output: Box<dyn Output>) -> Outcome {
        let Some(conv) = self.active.as_ref().map(|a| a.conv.clone()) else {
            return Outcome::Recording;
        };
        match self.finish("kept for preview") {
            Outcome::Send(recorded) => {
                let player = decode(&recorded.mp3).ok().map(|pcm| {
                    let mut player = Player::new(output);
                    player.load(pcm);
                    player
                });
                self.preview = Some(Preview {
                    conv,
                    recorded,
                    player,
                });
                Outcome::Recording
            }
            other => other,
        }
    }

    /// [`Self::stop`] into an output that plays nothing, and plays the preview.
    #[cfg(test)]
    pub(crate) fn play_preview_for_test(&mut self) {
        let _ = self.stop(Box::new(zalor_audio::FakeOutput::default()));
        let player = self.preview.as_mut().and_then(|p| p.player.as_mut());
        player.expect("a preview").play().expect("the fake plays");
    }

    /// Ends the recording and encodes it; `how` is logged when that works.
    fn finish(&mut self, how: &str) -> Outcome {
        let Some(a) = self.active.take() else {
            return Outcome::Recording;
        };
        let done = a.recorder.capture.finish();
        a.recorder
            .capture
            .log_end(if done.is_ok() { how } else { "failed" });
        match done {
            Ok(r) => Outcome::Send(r),
            Err(e) => Outcome::Dropped(Some(error_text(&e))),
        }
    }

    /// The preview bar: discard, play or pause, the position, send.
    fn show_preview(&mut self, ui: &mut Ui) -> Outcome {
        let confirming = self.confirming;
        let Some(preview) = &mut self.preview else {
            return Outcome::Recording;
        };
        let p = crate::theme::palette(ui);
        let mut cancel = !confirming && ui.input(crate::app::plain_escape);
        let mut send = false;
        let mut row = bar_row(ui);
        let ui = &mut row;
        if button(ui, crate::icons::X, t("voice_rec.cancel"), None) {
            cancel = true;
        }
        let playing = preview.player.as_ref().is_some_and(Player::is_playing);
        let (icon, hint) = if playing {
            (crate::icons::PAUSE, t("voice_rec.pause"))
        } else {
            (crate::icons::PLAY, t("voice_rec.play"))
        };
        if let Some(player) = &mut preview.player
            && button(ui, icon, hint, None)
            && let Err(e) = player.toggle()
        {
            log::warn!("cannot play the recording: {e}");
            preview.player = None;
        }
        let at = preview
            .player
            .as_ref()
            .filter(|p| p.position_ms() > 0)
            .map_or(preview.recorded.duration_ms, Player::position_ms);
        ui.label(egui::RichText::new(clock(at)).monospace().color(p.text));
        let send_side = input_mode::target(ui.ctx(), size::CONTROL);
        let width = (ui.available_width() - send_side - space::XL).max(40.0);
        let (track, _) = ui.allocate_exact_size(Vec2::new(width, 4.0), Sense::hover());
        ui.painter().rect_filled(track, radius::HAIR, p.divider);
        let progress = preview.player.as_ref().map_or(0.0, Player::progress);
        let mut done = track;
        done.set_width(track.width() * progress.clamp(0.0, 1.0));
        ui.painter().rect_filled(done, radius::HAIR, p.primary);
        if button(
            ui,
            crate::icons::PAPER_PLANE_RIGHT,
            t("voice_rec.send"),
            Some(p.primary),
        ) {
            send = true;
        }
        if preview.player.as_ref().is_some_and(Player::is_playing) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        if cancel {
            self.cancel();
            return Outcome::Dropped(None);
        }
        if send && let Some(preview) = self.preview.take() {
            return Outcome::Send(preview.recorded);
        }
        Outcome::Recording
    }

    /// Draws the bar in place of the composer, 56 px tall.
    pub fn show(&mut self, ui: &mut Ui) -> Outcome {
        let outcome = self.show_bar(ui);
        if !self.confirming {
            return outcome;
        }
        // The bar may have sent or dropped the recording this frame.
        if !self.is_recording() {
            self.confirming = false;
            return outcome;
        }
        let (choice, ()) = ConfirmDialog::new(
            "zalor-voice-discard",
            t("voice_rec.discard_title"),
            t("voice_rec.discard"),
        )
        .danger()
        .show(ui.ctx(), |ui| {
            ui.label(t("voice_rec.discard_body"));
        });
        match choice {
            Some(Choice::Confirm) => {
                self.cancel();
                Outcome::Dropped(None)
            }
            Some(Choice::Cancel) => {
                self.confirming = false;
                outcome
            }
            None => outcome,
        }
    }

    fn show_bar(&mut self, ui: &mut Ui) -> Outcome {
        if self.preview.is_some() {
            return self.show_preview(ui);
        }
        let Some(active) = &self.active else {
            return Outcome::Recording;
        };
        let meter = active.recorder.capture.snapshot();
        let elapsed = active.started.elapsed();
        let p = crate::theme::palette(ui);
        let mut cancel = !self.confirming && ui.input(crate::app::plain_escape);
        let mut send = false;
        let mut stop = false;
        let mut row = bar_row(ui);
        let ui = &mut row;
        if button(ui, crate::icons::X, t("voice_rec.cancel"), None) {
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
        let buttons_w = 2.0 * input_mode::target(ui.ctx(), size::CONTROL) + space::XL;
        let width = (ui.available_width() - buttons_w - space::M).max(40.0);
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
        if button(ui, crate::icons::STOP, t("voice_rec.preview"), None) {
            stop = true;
        }
        if button(
            ui,
            crate::icons::PAPER_PLANE_RIGHT,
            t("voice_rec.send"),
            Some(p.primary),
        ) {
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
            return self.finish("sent");
        }
        if stop {
            ui.ctx().request_repaint();
            return self.stop(default_output());
        }
        Outcome::Recording
    }
}

/// The bar's row, 56 px tall.
fn bar_row(ui: &mut Ui) -> Ui {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(10.0, 8.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = space::M;
    row
}

/// One of the bar's round buttons; whether it was clicked.
fn button(ui: &mut Ui, icon: &str, hint: &str, color: Option<Color32>) -> bool {
    IconButton::new(icon, hint).color(color).show(ui).clicked()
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
        let Outcome::Send(r) = v.finish("sent") else {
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
            v.finish("sent"),
            Outcome::Dropped(Some(t("voice_rec.too_short").to_owned()))
        );
    }

    #[test]
    fn stopping_keeps_the_recording_to_listen_to_before_sending() {
        let out = zalor_audio::FakeOutput::default();
        let mut v = VoiceRecorder::default();
        v.start_with(&conv(), recorder(2000));
        assert_eq!(v.stop(Box::new(out.clone())), Outcome::Recording);
        assert!(v.is_active(&conv()) && v.is_recording());
        let preview = v.preview.as_mut().expect("a preview");
        assert_eq!(preview.recorded.duration_ms, 2000);
        let player = preview.player.as_mut().expect("the MP3 plays back");
        player.play().unwrap();
        assert!(player.is_playing());
        assert!(!v.is_active(&ConvId::new("b")));
        v.cancel();
        assert!(!v.is_recording());
    }

    #[test]
    fn holding_stops_a_preview_that_is_playing() {
        let mut v = VoiceRecorder::default();
        v.start_with(&conv(), recorder(2000));
        v.stop(Box::new(zalor_audio::FakeOutput::default()));
        assert!(!v.needs_the_bar());
        let player = v.preview.as_mut().and_then(|p| p.player.as_mut()).unwrap();
        player.play().unwrap();
        assert!(v.needs_the_bar());
        v.hold();
        assert!(!v.needs_the_bar() && v.is_active(&conv()));
    }

    #[test]
    fn stopping_a_short_recording_drops_it() {
        let mut v = VoiceRecorder::default();
        v.start_with(&conv(), recorder(300));
        let got = v.stop(Box::new(zalor_audio::FakeOutput::default()));
        assert!(matches!(got, Outcome::Dropped(Some(_))));
        assert!(!v.is_recording());
    }

    #[test]
    fn microphone_errors_have_texts() {
        assert_eq!(error_text(&RecordError::NoDevice), t("voice_rec.no_mic"));
        let asking = error_text(&RecordError::AskingPermission);
        let refused = error_text(&RecordError::NoPermission);
        assert!(asking != refused && !refused.starts_with("voice_rec."));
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
