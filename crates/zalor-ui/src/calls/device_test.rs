//! "Check before a call" in Settings > Calls: the microphone with a level meter, a tone on the
//! speaker, and the camera's picture. Everything stops when the page is left or a call starts.

use egui::{ColorImage, RichText, TextureHandle, TextureOptions, Ui, vec2};
use zalor_audio::{Meter, MicAccess, Output, Pcm, Player, Recorder, devices};
use zalor_model::{VideoFeed, VideoSource};

use crate::calls::{Capture, call_controls};
use crate::components::button::Button;
use crate::components::section::card;
use crate::i18n::t;
use crate::theme;
use crate::tokens::{radius, space, status, text};

/// A level under this (0..1) counts as silence.
const HEARD: f32 = 0.05;

/// The devices there are to check.
#[derive(Clone, Copy)]
pub(crate) struct Has {
    pub mic: bool,
    pub speaker: bool,
    pub camera: bool,
}

/// What the check holds open.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of one view"
)]
pub(crate) struct DeviceTest {
    mic: Option<Recorder>,
    /// The microphone picked something up since the test began.
    heard: bool,
    mic_error: bool,
    speaker: Option<Player>,
    speaker_error: bool,
    camera: bool,
    /// What the backend was last told about the camera.
    camera_sent: bool,
    picture: Option<(u64, TextureHandle)>,
    /// The page drew the card this frame.
    drawn: bool,
    /// The check that waits for the answer to the system's permission question.
    waiting: Option<Capture>,
    /// The check the system does not allow.
    refused: Option<Capture>,
}

/// Whether `what` may be used; a system that asks nobody allows it.
fn access(what: Capture, ask: bool) -> MicAccess {
    call_controls().map_or(MicAccess::Granted, |c| (c.access)(what, ask))
}

/// A second of a soft two-note chime.
fn tone() -> Pcm {
    const RATE: u32 = 48_000;
    let samples = (0..RATE)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "under 48000")]
            let s = i as f32 / RATE as f32;
            let hz = if i < RATE / 2 { 523.25 } else { 659.25 };
            // Fade the ends of each note so that it does not click.
            let note = (s % 0.5) / 0.5;
            let envelope = (note.min(1.0 - note) * 20.0).min(1.0);
            (s * hz * std::f32::consts::TAU).sin() * 0.25 * envelope
        })
        .collect();
    Pcm {
        rate: RATE,
        channels: 1,
        samples,
    }
}

/// The loudest of the newest bars.
fn level(meter: &Meter) -> f32 {
    meter.bars.iter().rev().take(3).copied().fold(0.0, f32::max)
}

impl DeviceTest {
    /// The user asked to check `what`, or the system's question about it was answered: starts
    /// the check when allowed, waits while the question is up, and says so when refused.
    fn check(&mut self, what: Capture, access: MicAccess) {
        self.waiting = None;
        self.refused = None;
        match (access, what) {
            (MicAccess::Granted, Capture::Microphone) => self.start_mic(),
            (MicAccess::Granted, Capture::Camera) => self.camera = true,
            (MicAccess::Asking, _) => self.waiting = Some(what),
            (MicAccess::Denied, _) => self.refused = Some(what),
        }
    }

    /// Why a check does not run, and the way to change that.
    fn refusal(&self, ui: &mut Ui, what: Capture) {
        if self.refused != Some(what) {
            return;
        }
        let key = match what {
            Capture::Microphone => "voice_rec.no_permission",
            Capture::Camera => "call.camera_denied",
        };
        ui.label(RichText::new(t(key)).color(status::DECLINE));
        if Button::secondary(t("call.open_settings"))
            .show(ui)
            .clicked()
            && let Some(controls) = call_controls()
        {
            (controls.app_settings)();
        }
    }

    fn start_mic(&mut self) {
        self.heard = false;
        match zalor_audio::start_recording(devices::current().input.as_deref()) {
            Ok(r) => {
                self.mic = Some(r);
                self.mic_error = false;
            }
            Err(e) => {
                log::warn!("call check: microphone: {e}");
                self.mic_error = true;
            }
        }
    }

    fn play(&mut self, output: Box<dyn Output>) {
        let mut player = Player::new(output);
        player.load(tone());
        self.speaker_error = player.play().is_err();
        self.speaker = Some(player);
    }

    /// Draws the card, with the parts there is a device for.
    pub(crate) fn show(&mut self, ui: &mut Ui, feed: &VideoFeed, has: Has) {
        if !(has.mic || has.speaker || has.camera) {
            return;
        }
        self.drawn = true;
        if let Some(what) = self.waiting {
            match access(what, false) {
                MicAccess::Asking => ui
                    .ctx()
                    .request_repaint_after(std::time::Duration::from_millis(200)),
                answered => self.check(what, answered),
            }
        }
        let p = theme::palette(ui);
        card(ui, t("calls.check"), |ui| {
            let label = if self.mic.is_some() {
                t("calls.check_mic_stop")
            } else {
                t("calls.check_mic")
            };
            if has.mic && Button::secondary(label).show(ui).clicked() && self.mic.take().is_none() {
                self.check(Capture::Microphone, access(Capture::Microphone, true));
            }
            self.refusal(ui, Capture::Microphone);
            if let Some(mic) = &self.mic {
                let meter = mic.capture.snapshot();
                if meter.error.is_some() || meter.full {
                    self.mic_error = meter.error.is_some();
                    self.mic = None;
                } else {
                    let now = level(&meter);
                    self.heard |= now > HEARD;
                    ui.add(
                        egui::ProgressBar::new(now.clamp(0.0, 1.0))
                            .desired_width(ui.available_width().min(320.0))
                            .fill(p.primary_fill),
                    );
                    let note = if self.heard {
                        "calls.check_mic_heard"
                    } else {
                        "calls.check_mic_speak"
                    };
                    ui.label(RichText::new(t(note)).size(crate::theme::scaled(text::CAPTION)));
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
            if self.mic_error {
                ui.label(RichText::new(t("call.device_failed")).color(status::DECLINE));
            }
            ui.add_space(space::M);
            if has.speaker
                && Button::secondary(t("calls.check_speaker"))
                    .show(ui)
                    .clicked()
            {
                self.play(zalor_audio::default_output());
            }
            if self.speaker_error {
                ui.label(RichText::new(t("call.no_speaker")).color(status::DECLINE));
            }
            if has.camera {
                ui.add_space(space::M);
                let label = if self.camera {
                    t("calls.check_camera_stop")
                } else {
                    t("calls.check_camera")
                };
                if Button::secondary(label).show(ui).clicked() {
                    if self.camera {
                        self.camera = false;
                    } else {
                        self.check(Capture::Camera, access(Capture::Camera, true));
                    }
                }
                self.refusal(ui, Capture::Camera);
                if self.camera {
                    self.preview(ui, feed);
                }
            }
        });
    }

    fn preview(&mut self, ui: &mut Ui, feed: &VideoFeed) {
        let (generation, image) = feed.latest(VideoSource::Local);
        if self.picture.as_ref().is_none_or(|p| p.0 != generation)
            && let Some(image) = image
        {
            let size = [image.width as usize, image.height as usize];
            let pixels = ColorImage::from_rgba_unmultiplied(size, &image.rgba);
            let texture = ui
                .ctx()
                .load_texture("zalor-call-check", pixels, TextureOptions::LINEAR);
            self.picture = Some((generation, texture));
        }
        if let Some((_, texture)) = &self.picture {
            let size = texture.size_vec2();
            let width = ui.available_width().min(320.0);
            ui.add(
                egui::Image::from_texture((
                    texture.id(),
                    vec2(width, width * size.y / size.x.max(1.0)),
                ))
                .corner_radius(egui::CornerRadius::same(radius::CARD)),
            );
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Nobody sees the check (the window is closed, minimized, locked, in the background, or
    /// signed out), and no frame may draw: everything it holds is let go now. `Some(false)`:
    /// the camera preview has to stop.
    ///
    /// The system's permission question itself takes the app out of sight: with
    /// `keep_question`, a check that waits for its answer goes on waiting.
    pub(crate) fn stop(&mut self, keep_question: bool) -> Option<bool> {
        let waiting = self.waiting;
        self.drawn = false;
        let camera = self.end_frame(false);
        if keep_question {
            self.waiting = waiting;
        }
        camera
    }

    /// As if the camera check had been running for a while.
    #[cfg(test)]
    pub(crate) fn run_camera_for_test(&mut self) {
        self.camera = true;
        self.camera_sent = true;
        self.drawn = true;
    }

    #[cfg(test)]
    pub(crate) fn holds_camera(&self) -> bool {
        self.camera || self.camera_sent
    }

    /// Call once a frame after the settings were drawn: releases what a page that is gone (or a
    /// call) no longer shows. `Some(on)`: the camera preview has to start or stop.
    pub(crate) fn end_frame(&mut self, in_call: bool) -> Option<bool> {
        if !std::mem::take(&mut self.drawn) || in_call {
            self.mic = None;
            self.speaker = None;
            self.camera = false;
            self.mic_error = false;
            self.speaker_error = false;
            self.waiting = None;
            self.refused = None;
        }
        if !self.camera {
            self.picture = None;
        }
        (self.camera != self.camera_sent).then(|| {
            self.camera_sent = self.camera;
            self.camera
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_the_page_or_a_call_turns_the_camera_off() {
        let mut test = DeviceTest {
            camera: true,
            drawn: true,
            ..DeviceTest::default()
        };
        assert_eq!(test.end_frame(false), Some(true));
        test.drawn = true;
        assert_eq!(test.end_frame(false), None);
        assert_eq!(test.end_frame(false), Some(false), "page gone");
        test.camera = true;
        test.drawn = true;
        assert_eq!(test.end_frame(false), Some(true));
        test.drawn = true;
        assert_eq!(test.end_frame(true), Some(false), "a call");
    }

    #[test]
    fn the_check_waits_through_the_question_and_goes_on_when_allowed() {
        let mut test = DeviceTest::default();
        test.check(Capture::Camera, MicAccess::Asking);
        assert!(!test.holds_camera());
        // The question takes the app out of sight.
        assert_eq!(test.stop(true), None);
        assert_eq!(test.waiting, Some(Capture::Camera));
        test.check(Capture::Camera, MicAccess::Granted);
        test.drawn = true;
        assert_eq!(test.end_frame(false), Some(true), "the camera starts");
        assert_eq!((test.waiting, test.refused), (None, None));
    }

    #[test]
    fn a_refused_check_stays_off_and_leaving_forgets_the_question() {
        let mut test = DeviceTest::default();
        test.check(Capture::Camera, MicAccess::Asking);
        test.check(Capture::Camera, MicAccess::Denied);
        assert!(!test.holds_camera());
        assert_eq!(test.refused, Some(Capture::Camera));
        test.check(Capture::Microphone, MicAccess::Asking);
        assert!(
            test.mic.is_none() && !test.mic_error,
            "nothing is recorded yet"
        );
        // The page is left, or the app locked.
        test.drawn = true;
        assert_eq!(test.end_frame(false), None);
        assert_eq!(test.end_frame(false), None);
        assert_eq!(test.waiting, None);
        test.check(Capture::Camera, MicAccess::Asking);
        assert_eq!(test.stop(false), None);
        assert_eq!(test.waiting, None);
    }

    #[test]
    fn the_answer_is_picked_up_by_the_page() {
        static ALLOWED: crate::calls::CallControls = crate::calls::CallControls {
            speaker_on: || false,
            set_speaker: |_| {},
            flip_camera: || {},
            access: |_, ask| {
                assert!(!ask, "asked once");
                MicAccess::Granted
            },
            app_settings: || {},
        };
        crate::calls::set_test_call_controls(&ALLOWED);
        let mut test = DeviceTest {
            waiting: Some(Capture::Camera),
            ..DeviceTest::default()
        };
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let has = Has {
            mic: true,
            speaker: true,
            camera: true,
        };
        ctx.run_ui(egui::RawInput::default(), |ui| {
            test.show(ui, &VideoFeed::default(), has);
        })
        .textures_delta
        .clear();
        assert_eq!(test.end_frame(false), Some(true));
    }

    #[test]
    fn the_tone_is_quiet_and_does_not_click() {
        let pcm = tone();
        assert_eq!(pcm.samples.len(), 48_000);
        assert!(pcm.samples.iter().all(|s| s.abs() <= 0.25));
        assert!(pcm.samples[0].abs() < 0.01 && pcm.samples[47_999].abs() < 0.01);
    }
}
