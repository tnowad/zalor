//! The check's page: one step at a time, what should happen, and "Did it?".

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use egui::{RichText, Ui};
use zalor_audio::{Player, Recorder};

use super::report::{self, KEPT, Results};
use super::{BACK_SEEN, Outcome, SHARE_CAME_BACK, SHARED_WORDS, Step, sound};
use crate::attach::pick::{self, PickKind};
use crate::components::button::Button;
use crate::components::section::card;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{loading, note};
use crate::i18n::{t, tf};
use crate::tokens::{size, space, text};
use crate::{theme, vitals_start};

/// How long the microphone records.
const RECORD_S: f64 = 2.0;
/// How long the drawing speed is measured.
const MEASURE_S: f64 = 3.0;

/// The check while its page is open.
#[derive(Default)]
pub(crate) struct Run {
    at: usize,
    loaded: bool,
    results: Results,
    /// What this step is doing now; dropped with the step.
    now: Now,
    report: Option<String>,
}

#[derive(Default)]
struct Now {
    recorder: Option<(Recorder, f64)>,
    player: Option<Player>,
    background: bool,
    /// Frame measurement: when it began, when the last frame was, how many, the longest.
    measure: Option<(f64, f64, u32, f64)>,
    picked: Option<Receiver<Vec<PathBuf>>>,
    typed: String,
    /// The largest space taken at the bottom while the field was used.
    bottom: f32,
    started: bool,
    camera: bool,
    /// The counters as they were when the step came up.
    backs: u64,
    shares: u64,
    drag: Option<egui::Vec2>,
    /// What went wrong, as a language key.
    problem: Option<&'static str>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.leave_step();
    }
}

impl Run {
    pub(super) fn steps() -> Vec<Step> {
        let probe = super::probe().is_some();
        Step::ALL.into_iter().filter(|s| s.offered(probe)).collect()
    }

    fn leave_step(&mut self) {
        if self.now.background {
            sound::offer(None);
        }
        if self.now.camera
            && let Some(probe) = super::probe()
        {
            probe.stop_camera();
        }
        self.now = Now::default();
    }

    fn go(&mut self, at: usize) {
        self.leave_step();
        self.at = at;
        self.now.backs = BACK_SEEN.load(Ordering::Relaxed);
        self.now.shares = SHARE_CAME_BACK.load(Ordering::Relaxed);
        self.report = None;
    }

    pub(super) fn record(&mut self, step: Step, outcome: Outcome, measured: String) {
        if self.results.get(step) != Some((outcome, measured.as_str())) {
            self.results.set(step, outcome, measured);
            crate::diagnostics::save(KEPT, &self.results.write());
        }
    }

    #[cfg(test)]
    pub(super) fn open_at(&mut self, at: usize) {
        self.loaded = true;
        self.go(at);
    }

    /// The first step without a result: where a check that was left goes on.
    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Some(kept) = crate::diagnostics::read(KEPT) {
            self.results = Results::read(&kept);
        }
        let steps = Self::steps();
        let at = steps
            .iter()
            .position(|s| self.results.get(*s).is_none())
            .unwrap_or(steps.len());
        self.go(at);
    }
}

/// Draws the page. True: "Copy" or "Save" asks for the report that comes with it.
pub(crate) fn show(ui: &mut Ui, run: &mut Run) -> Option<(bool, String)> {
    run.load();
    let steps = Run::steps();
    if run.at >= steps.len() {
        return summary(ui, run, &steps);
    }
    let step = steps[run.at];
    let number = (run.at + 1).to_string();
    let total = steps.len().to_string();
    let probe = super::probe();
    let lacks = step
        .needs()
        .is_some_and(|part| !probe.as_ref().is_some_and(|p| p.has(part)));
    let mut verdict = None;
    card(
        ui,
        &tf("devcheck.step", &[("n", &number), ("total", &total)]),
        |ui| {
            ui.label(RichText::new(words(step).0).strong());
            if lacks {
                note::muted(ui, t("devcheck.absent"));
                return;
            }
            ui.label(words(step).1);
            ui.add_space(space::XS);
            body(ui, run, step);
            if let Some(problem) = run.now.problem {
                note::error(ui, t(problem));
            }
            if let Some((outcome, measured)) = run.results.get(step) {
                let word = match outcome {
                    Outcome::Worked => t("devcheck.worked"),
                    Outcome::Failed => t("devcheck.failed"),
                    Outcome::Skipped => t("devcheck.skipped"),
                    Outcome::Absent => t("devcheck.absent"),
                };
                note::muted(ui, format!("{word} {measured}"));
            }
            ui.add_space(space::S);
            ui.label(RichText::new(t("devcheck.did_it")).strong());
            ui.horizontal_wrapped(|ui| {
                if Button::secondary(t("devcheck.yes")).show(ui).clicked() {
                    verdict = Some(Outcome::Worked);
                }
                if Button::secondary(t("devcheck.no")).show(ui).clicked() {
                    verdict = Some(Outcome::Failed);
                }
            });
        },
    );
    if let Some(outcome) = verdict {
        let measured = run
            .results
            .get(step)
            .map_or_else(String::new, |r| r.1.to_owned());
        run.record(step, outcome, measured);
        run.go(run.at + 1);
        return None;
    }
    ui.horizontal_wrapped(|ui| {
        if Button::secondary(t("devcheck.back_step"))
            .enabled(run.at > 0)
            .show(ui)
            .clicked()
        {
            run.go(run.at - 1);
        }
        let next = if run.results.get(step).is_some() {
            t("devcheck.next")
        } else {
            t("devcheck.skip")
        };
        if Button::primary(next).show(ui).clicked() {
            if run.results.get(step).is_none() {
                let outcome = if lacks {
                    Outcome::Absent
                } else {
                    Outcome::Skipped
                };
                run.record(step, outcome, String::new());
            }
            run.go(run.at + 1);
        }
    });
    None
}

fn summary(ui: &mut Ui, run: &mut Run, steps: &[Step]) -> Option<(bool, String)> {
    let system = super::probe().map_or_else(
        || format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        |p| p.system(),
    );
    let whole = run
        .report
        .get_or_insert_with(|| report::build(&system, steps, &run.results))
        .clone();
    let mut asked = None;
    let mut again = false;
    card(ui, t("devcheck.done"), |ui| {
        note::muted(ui, t("devcheck.report_hint"));
        for line in whole.lines() {
            ui.add(egui::Label::new(line).wrap().selectable(true));
        }
        ui.add_space(space::XS);
        ui.horizontal_wrapped(|ui| {
            if Button::primary(t("diag.copy")).show(ui).clicked() {
                asked = Some((false, whole.clone()));
            }
            if Button::secondary(t("diag.save")).show(ui).clicked() {
                asked = Some((true, whole.clone()));
            }
            again = Button::secondary(t("devcheck.again")).show(ui).clicked();
        });
    });
    if again {
        if let Some(probe) = super::probe() {
            probe.reset();
        }
        run.results = Results::default();
        crate::diagnostics::save(KEPT, "");
        run.go(0);
    } else if Button::secondary(t("devcheck.back_step"))
        .show(ui)
        .clicked()
    {
        run.go(steps.len() - 1);
    }
    asked
}

/// The part of a step that does or measures something.
fn body(ui: &mut Ui, run: &mut Run, step: Step) {
    let probe = super::probe();
    match step {
        Step::Start => {
            if let Some(line) = vitals_start() {
                note::muted(ui, &line);
                run.record(step, Outcome::Worked, line);
            }
        }
        Step::Frames => frames(ui, run),
        Step::Keys => {
            if !run.now.started
                && let Some(probe) = probe
            {
                run.now.started = true;
                match probe.check_keys() {
                    Some(true) => run.record(step, Outcome::Worked, String::new()),
                    Some(false) => run.record(step, Outcome::Failed, String::new()),
                    None => run.record(step, Outcome::Absent, String::new()),
                }
            }
        }
        Step::Sound | Step::Headset => record(ui, run, step),
        Step::Background => background(ui, run),
        Step::Notification => notification(ui, run),
        Step::Alarm => alarm(ui, run),
        Step::Keyboard => keyboard(ui, run),
        Step::Back => {
            super::wait_for_back(ui.ctx());
            if BACK_SEEN.load(Ordering::Relaxed) != run.now.backs {
                run.record(step, Outcome::Worked, String::new());
            }
        }
        Step::Picker => picker(ui, run),
        Step::Camera => camera(ui, run),
        Step::Share => share(ui, run),
        Step::Finger => {
            let Some(probe) = probe else { return };
            if Button::secondary(t("devcheck.finger_ask"))
                .show(ui)
                .clicked()
            {
                run.now.started = true;
                probe.ask_finger(t("devcheck.finger"), t("common.cancel"));
            }
            if run.now.started {
                match probe.answers().finger {
                    Some(true) => run.record(step, Outcome::Worked, String::new()),
                    Some(false) => run.record(step, Outcome::Failed, String::new()),
                    None => ui.ctx().request_repaint_after(Duration::from_millis(300)),
                }
            }
        }
        Step::Drag => drag(ui, run),
    }
}

fn frames(ui: &mut Ui, run: &mut Run) {
    if Button::secondary(t("devcheck.measure"))
        .enabled(run.now.measure.is_none())
        .show(ui)
        .clicked()
    {
        let now = ui.input(|i| i.time);
        run.now.measure = Some((now, now, 0, 0.0));
    }
    let Some((from, last, count, longest)) = run.now.measure else {
        return;
    };
    loading::show(ui, None);
    ui.ctx().request_repaint();
    let now = ui.input(|i| i.time);
    let (count, longest) = if now > last {
        (count + 1, longest.max(now - last))
    } else {
        (count, longest)
    };
    if now - from < MEASURE_S {
        run.now.measure = Some((from, now, count, longest));
        return;
    }
    run.now.measure = None;
    let per_second = f64::from(count) / (now - from);
    let outcome = if per_second >= 30.0 {
        Outcome::Worked
    } else {
        Outcome::Failed
    };
    let measured = format!(
        "{per_second:.0} frames a second, longest {:.0} ms",
        longest * 1000.0
    );
    run.record(Step::Frames, outcome, measured);
}

/// Records for two seconds and plays it back.
fn record(ui: &mut Ui, run: &mut Run, step: Step) {
    if Button::secondary(t("devcheck.record"))
        .enabled(run.now.recorder.is_none())
        .show(ui)
        .clicked()
    {
        run.now.player = None;
        run.now.problem = None;
        match zalor_audio::start_recording(zalor_audio::devices::current().input.as_deref()) {
            Ok(recorder) => run.now.recorder = Some((recorder, ui.input(|i| i.time))),
            Err(e) => {
                log::warn!("device check: microphone: {e}");
                run.now.problem = Some("devcheck.no_microphone");
            }
        }
    }
    let Some((recorder, from)) = &run.now.recorder else {
        return;
    };
    ui.ctx().request_repaint_after(Duration::from_millis(100));
    if ui.input(|i| i.time) - from < RECORD_S {
        note::muted(ui, t("devcheck.recording"));
        return;
    }
    let loudest = recorder
        .capture
        .snapshot()
        .bars
        .iter()
        .copied()
        .fold(0.0_f32, f32::max);
    let done = recorder.capture.finish();
    run.now.recorder = None;
    run.now.player = done
        .ok()
        .and_then(|r| zalor_audio::decode(&r.mp3).ok())
        .and_then(sound::play);
    if run.now.player.is_none() {
        run.now.problem = Some("devcheck.no_playback");
    }
    // Kept for the report; the answer is still the user's.
    let measured = format!("microphone level {:.0}%", loudest * 100.0);
    let outcome = run.results.get(step).map(|r| r.0);
    if loudest < 0.02 {
        run.record(step, Outcome::Failed, measured);
    } else if outcome != Some(Outcome::Worked) {
        run.now.problem = run.now.problem.or(Some("devcheck.now_answer"));
    }
}

fn background(ui: &mut Ui, run: &mut Run) {
    if Button::secondary(t("devcheck.play_long"))
        .show(ui)
        .clicked()
    {
        run.now.player = sound::play(sound::beeps());
        run.now.background = run.now.player.is_some();
        run.now.problem = (!run.now.background).then_some("devcheck.no_playback");
        sound::offer(run.now.player.as_ref());
    }
    if run.now.player.as_ref().is_some_and(Player::is_playing) {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

fn notification(ui: &mut Ui, run: &mut Run) {
    let Some(probe) = super::probe() else { return };
    if Button::secondary(t("devcheck.post")).show(ui).clicked() {
        run.now.started = probe.post_notification(
            t("devcheck.title"),
            t("devcheck.notification_body"),
            t("devcheck.notification_button"),
            t("devcheck.notification_reply"),
        );
        run.now.problem = (!run.now.started).then_some("devcheck.notifications_off");
    }
    let answers = probe.answers();
    let yes_no = |v| {
        if v {
            t("devcheck.yes")
        } else {
            t("devcheck.no")
        }
    };
    note::muted(
        ui,
        tf(
            "devcheck.pressed",
            &[
                ("button", yes_no(answers.button)),
                ("reply", yes_no(answers.reply)),
            ],
        ),
    );
    if answers.button && answers.reply {
        run.record(Step::Notification, Outcome::Worked, String::new());
    } else if run.now.started {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

fn alarm(ui: &mut Ui, run: &mut Run) {
    let Some(probe) = super::probe() else { return };
    if Button::secondary(t("devcheck.set_alarm"))
        .show(ui)
        .clicked()
    {
        run.now.started = probe.set_alarm(t("devcheck.title"), t("devcheck.alarm_body"));
        run.now.problem = (!run.now.started).then_some("devcheck.notifications_off");
    }
    if let Some(late) = probe.answers().alarm_late_s {
        run.record(
            Step::Alarm,
            Outcome::Worked,
            format!("{late} s after it was due"),
        );
    } else if run.now.started {
        note::muted(ui, t("devcheck.alarm_set"));
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

fn keyboard(ui: &mut Ui, run: &mut Run) {
    TextField::new("device-check-field", &mut run.now.typed)
        .hint(t("devcheck.type_here"))
        .style(FieldStyle::Filled)
        .width(ui.available_width())
        .show(ui);
    // The text is only there to raise the keyboard.
    run.now.typed.truncate(0x40);
    let (window, content) = ui.input(|i| (i.viewport_rect(), i.content_rect()));
    let (top, bottom) = (
        content.top() - window.top(),
        window.bottom() - content.bottom(),
    );
    run.now.bottom = run.now.bottom.max(bottom);
    let measured = format!(
        "window {:.0}x{:.0}, top edge {top:.0}, bottom up to {:.0}",
        window.width(),
        window.height(),
        run.now.bottom
    );
    note::muted(ui, &measured);
    if run.results.get(Step::Keyboard).is_none() && run.now.bottom > window.height() * 0.2 {
        // Kept for the report once the keyboard has come up; the answer is the user's.
        run.results.set(Step::Keyboard, Outcome::Skipped, measured);
    }
}

fn picker(ui: &mut Ui, run: &mut Run) {
    ui.horizontal_wrapped(|ui| {
        for (label, kind) in [
            ("devcheck.pick_photo", PickKind::Photos),
            ("devcheck.pick_file", PickKind::Files),
        ] {
            if Button::secondary(t(label))
                .enabled(run.now.picked.is_none())
                .show(ui)
                .clicked()
            {
                run.now.picked = Some(pick::spawn_dialog(kind));
            }
        }
    });
    let Some(picked) = &run.now.picked else {
        return;
    };
    match picked.try_recv() {
        Ok(files) => {
            run.now.picked = None;
            if !files.is_empty() {
                let measured = format!("{} came back", files.len());
                run.record(Step::Picker, Outcome::Worked, measured);
                // The phone's are private copies; a computer's are the user's own files.
                if super::probe().is_some()
                    && let Some(platform) = crate::platform::get()
                {
                    platform.discard(&files);
                }
            }
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => run.now.picked = None,
    }
}

fn camera(ui: &mut Ui, run: &mut Run) {
    let Some(probe) = super::probe() else { return };
    if Button::secondary(t("devcheck.open_camera"))
        .enabled(!run.now.camera)
        .show(ui)
        .clicked()
    {
        let access = crate::calls::call_controls().map_or(zalor_audio::MicAccess::Granted, |c| {
            (c.access)(crate::calls::Capture::Camera, true)
        });
        if access == zalor_audio::MicAccess::Granted {
            run.now.problem = None;
            run.now.camera = true;
            probe.start_camera();
        } else {
            run.now.problem = Some("devcheck.allow_camera");
        }
    }
    if run.now.camera {
        let pictures = probe.camera_pictures();
        note::muted(ui, tf("devcheck.pictures", &[("n", &pictures.to_string())]));
        if pictures >= 10 {
            probe.stop_camera();
            run.now.camera = false;
            run.record(Step::Camera, Outcome::Worked, "pictures arrived".into());
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
    }
}

fn share(ui: &mut Ui, run: &mut Run) {
    if Button::secondary(t("devcheck.share_now"))
        .show(ui)
        .clicked()
        && let Some(probe) = super::probe()
    {
        probe.share_text(SHARED_WORDS);
    }
    if SHARE_CAME_BACK.load(Ordering::Relaxed) != run.now.shares {
        run.record(Step::Share, Outcome::Worked, String::new());
    }
}

fn drag(ui: &mut Ui, run: &mut Run) {
    let width = ui.available_width().min(320.0);
    let (area, _) = ui.allocate_exact_size(egui::vec2(width, 140.0), egui::Sense::hover());
    let p = theme::palette(ui);
    let radius = size::TOUCH_TARGET / 2.0;
    let home = area.left_center() + egui::vec2(radius + space::S, 0.0);
    let target = area.right_center() - egui::vec2(radius + space::S, 0.0);
    let at = home + run.now.drag.unwrap_or_default();
    let dot = ui.interact(
        egui::Rect::from_center_size(at, egui::Vec2::splat(size::TOUCH_TARGET)),
        ui.scope_id().with("device-check-dot"),
        egui::Sense::drag(),
    );
    if dot.dragged() {
        run.now.drag = Some(run.now.drag.unwrap_or_default() + dot.drag_delta());
    }
    if dot.drag_stopped() && at.distance(target) <= radius {
        run.record(Step::Drag, Outcome::Worked, String::new());
    }
    let painter = ui.painter();
    painter.circle_stroke(target, radius + 4.0, (2.0, p.text_secondary));
    painter.circle_filled(at, radius, p.primary);
    ui.label(
        RichText::new(t("devcheck.drag_to"))
            .size(theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

/// A step's name and what should happen.
fn words(step: Step) -> (&'static str, &'static str) {
    let (name, hint) = match step {
        Step::Start => ("devcheck.start", "devcheck.start_hint"),
        Step::Frames => ("devcheck.frames", "devcheck.frames_hint"),
        Step::Keys => ("devcheck.keys", "devcheck.keys_hint"),
        Step::Sound => ("devcheck.sound", "devcheck.sound_hint"),
        Step::Background => ("devcheck.background", "devcheck.background_hint"),
        Step::Headset => ("devcheck.headset", "devcheck.headset_hint"),
        Step::Notification => ("devcheck.notification", "devcheck.notification_hint"),
        Step::Alarm => ("devcheck.alarm", "devcheck.alarm_hint"),
        Step::Keyboard => ("devcheck.keyboard", "devcheck.keyboard_hint"),
        Step::Back => ("devcheck.back", "devcheck.back_hint"),
        Step::Picker => ("devcheck.picker", "devcheck.picker_hint"),
        Step::Camera => ("devcheck.camera", "devcheck.camera_hint"),
        Step::Share => ("devcheck.share", "devcheck.share_hint"),
        Step::Finger => ("devcheck.finger", "devcheck.finger_hint"),
        Step::Drag => ("devcheck.drag", "devcheck.drag_hint"),
    };
    (t(name), t(hint))
}
