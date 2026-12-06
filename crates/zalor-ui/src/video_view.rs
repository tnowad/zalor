//! The pictures of a 1-1 video call: the peer's camera filling the stage, our camera as a
//! picture-in-picture in the corner, and a control row (camera, mute, hang up, back to the chats,
//! full screen). Minimized, the chats come back and the peer's picture floats in a small corner
//! window that opens the call again.
//!
//! The pictures come from the [`VideoFeed`] already converted to RGBA by the media threads; this
//! only uploads a texture when a picture's generation changed. While the peer's camera is off (or
//! nothing arrived yet) its avatar and name show instead.

use crate::i18n::t;
use egui::{
    Color32, ColorImage, CornerRadius, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2, pos2,
    vec2,
};
use zalor_model::{Call, CallPhase, State, Timestamp, VideoFeed, VideoSource};

use crate::call_bar::{self, CallAction, RED, filled};
use crate::{avatar, theme};

/// Height of the control row at the bottom of the stage.
pub const CONTROLS_HEIGHT: f32 = 64.0;
const MARGIN: f32 = 16.0;
const PIP_MIN: f32 = 96.0;
const PIP_MAX: f32 = 280.0;

/// A picture uploaded as a texture, and the feed generation it shows.
#[derive(Default)]
struct Tex {
    generation: u64,
    handle: Option<TextureHandle>,
}

impl Tex {
    fn update(&mut self, ctx: &egui::Context, name: &str, feed: &VideoFeed, source: VideoSource) {
        let (generation, image) = feed.latest(source);
        if generation == self.generation {
            return;
        }
        self.generation = generation;
        let Some(image) = image else {
            self.handle = None;
            return;
        };
        if image.width == 0
            || image.height == 0
            || image.rgba.len() != image.width as usize * image.height as usize * 4
        {
            log::warn!("ignoring an empty video frame");
            self.handle = None;
            return;
        }
        let color = ColorImage::from_rgba_unmultiplied(
            [image.width as usize, image.height as usize],
            &image.rgba,
        );
        match &mut self.handle {
            Some(h) if h.size() == color.size => h.set(color, TextureOptions::LINEAR),
            _ => self.handle = crate::texture::load(ctx, name, color, TextureOptions::LINEAR),
        }
    }

    fn size(&self) -> Option<Vec2> {
        self.handle.as_ref().map(TextureHandle::size_vec2)
    }
}

/// Where things go on the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageLayout {
    /// The peer's picture, fitted (letterboxed) into the area above the controls.
    pub remote: Option<Rect>,
    /// Our picture in the bottom-right corner, above the controls.
    pub pip: Option<Rect>,
    /// The control row.
    pub controls: Rect,
}

/// Lays out a stage of `stage` for a peer picture of `remote` pixels and ours of `local`.
pub fn layout(stage: Rect, remote: Option<Vec2>, local: Option<Vec2>) -> StageLayout {
    let controls = Rect::from_min_max(
        pos2(
            stage.min.x,
            (stage.max.y - CONTROLS_HEIGHT).max(stage.min.y),
        ),
        stage.max,
    );
    let area = Rect::from_min_max(stage.min, pos2(stage.max.x, controls.min.y));
    let fit = |size: Vec2, into: Rect| -> Rect {
        if size.x <= 0.0 || size.y <= 0.0 || into.width() <= 0.0 || into.height() <= 0.0 {
            return Rect::from_center_size(into.center(), Vec2::ZERO);
        }
        let k = (into.width() / size.x).min(into.height() / size.y);
        Rect::from_center_size(into.center(), size * k)
    };
    let remote = remote.map(|s| fit(s, area));
    let pip = local.map(|s| {
        let aspect = if s.x > 0.0 && s.y > 0.0 {
            s.x / s.y
        } else {
            16.0 / 9.0
        };
        let mut w = (area.width() * 0.25).clamp(PIP_MIN, PIP_MAX);
        let mut h = w / aspect;
        // A tall window: keep the preview under half the height.
        let max_h = (area.height() * 0.4).max(1.0);
        if h > max_h {
            h = max_h;
            w = h * aspect;
        }
        let max = pos2(area.max.x - MARGIN, area.max.y - MARGIN);
        Rect::from_min_max(pos2(max.x - w, max.y - h), max)
    });
    StageLayout {
        remote,
        pip,
        controls,
    }
}

/// The video call's view state: textures, minimized, full screen.
#[derive(Default)]
pub struct VideoView {
    remote: Tex,
    local: Tex,
    minimized: bool,
    fullscreen: bool,
    /// The call the state belongs to (a new call opens un-minimized).
    call_id: Option<u32>,
}

impl VideoView {
    /// Whether the stage takes the window for `call` (a video call past the incoming prompt,
    /// not minimized).
    pub fn takes_window(&self, call: Option<&Call>) -> bool {
        call.is_some_and(|c| c.video && c.phase != CallPhase::Incoming) && !self.minimized
    }

    /// The uploaded pictures' sizes (remote, local).
    #[cfg(test)]
    pub fn texture_sizes(&self) -> (Option<Vec2>, Option<Vec2>) {
        (self.remote.size(), self.local.size())
    }

    /// Keeps the textures current and drops them when there is no video call.
    pub fn sync(&mut self, ctx: &egui::Context, call: Option<&Call>, feed: &VideoFeed) {
        let video = call.filter(|c| c.video);
        let id = video.and_then(|c| c.call_id);
        if id != self.call_id {
            self.call_id = id;
            self.minimized = false;
        }
        let Some(call) = video else {
            if self.fullscreen {
                self.fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            self.remote = Tex::default();
            self.local = Tex::default();
            return;
        };
        self.remote
            .update(ctx, "zalor-video-remote", feed, VideoSource::Remote);
        self.local
            .update(ctx, "zalor-video-local", feed, VideoSource::Local);
        if !call.peer_camera_on {
            // Its last (frozen) picture would mislead; the avatar shows instead.
            self.remote.handle = None;
        }
        if !call.camera_on {
            self.local.handle = None;
        }
    }

    /// The full stage in `ui`. Returns what the user asked for.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        model: &State,
        call: &Call,
        now: Timestamp,
    ) -> Option<CallAction> {
        let stage = ui.max_rect();
        ui.painter().rect_filled(stage, 0.0, Color32::from_gray(18));
        let l = layout(stage, self.remote.size(), self.local.size());
        match (&self.remote.handle, l.remote) {
            (Some(tex), Some(rect)) => {
                egui::Image::from_texture(tex).paint_at(ui, rect);
            }
            _ => peer_placeholder(ui, model, stage, l.controls.min.y, call, now),
        }
        if let (Some(tex), Some(rect)) = (&self.local.handle, l.pip) {
            egui::Image::from_texture(tex)
                .corner_radius(CornerRadius::same(8))
                .paint_at(ui, rect);
            ui.painter().rect_stroke(
                rect,
                8.0,
                egui::Stroke::new(1.5, Color32::from_white_alpha(120)),
                egui::StrokeKind::Outside,
            );
        }
        self.controls(ui, l.controls, call)
    }

    fn controls(&mut self, ui: &mut Ui, rect: Rect, call: &Call) -> Option<CallAction> {
        let mut action = None;
        let inner = rect.shrink2(vec2(MARGIN, 12.0));
        // A narrow window keeps four smaller buttons (no full screen).
        let narrow = inner.width() < 560.0;
        let (min_width, gap) = if narrow { (72.0, 8.0) } else { (96.0, 12.0) };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        ui.spacing_mut().item_spacing.x = gap;
        let grey = Color32::from_white_alpha(40);
        let button = |label: &str, fill| filled(label, fill).min_size(vec2(min_width, 32.0));
        let count = if narrow { 4.0 } else { 5.0 };
        let total = count * (min_width + 8.0) + (count - 1.0) * gap;
        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
        let camera = if call.camera_on {
            t("call.camera_off")
        } else {
            t("call.camera_on")
        };
        if ui
            .add(button(camera, grey))
            .on_hover_text(t("call.camera_tip"))
            .clicked()
        {
            action = Some(CallAction::Camera(!call.camera_on));
        }
        let mute = if call.muted {
            t("call.unmute")
        } else {
            t("call.mute")
        };
        if ui
            .add(button(mute, grey))
            .on_hover_text(t("call.mute_tip"))
            .clicked()
        {
            action = Some(CallAction::Mute(!call.muted));
        }
        if call.phase != CallPhase::Ending && ui.add(button(t("call.hang_up"), RED)).clicked() {
            action = Some(CallAction::HangUp);
        }
        if ui
            .add(button(t("call.chats"), grey))
            .on_hover_text(t("call.back_tip"))
            .clicked()
        {
            self.minimized = true;
        }
        if !narrow {
            let label = if self.fullscreen {
                t("call.exit_full")
            } else {
                t("call.full_screen")
            };
            if ui.add(button(label, grey)).clicked() {
                self.fullscreen = !self.fullscreen;
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
        }
        action
    }

    /// Minimized: the peer's picture (or name) in a small window in the bottom-right corner;
    /// a click opens the call again.
    pub fn show_mini(&mut self, ctx: &egui::Context, call: &Call, now: Timestamp) {
        let screen = ctx.content_rect();
        let width = (screen.width() * 0.22).clamp(140.0, 240.0);
        let size = self
            .remote
            .size()
            .map_or(vec2(width, width * 9.0 / 16.0), |s| {
                vec2(width, width * s.y / s.x.max(1.0))
            });
        let pos = pos2(
            screen.max.x - size.x - MARGIN,
            screen.max.y - size.y - MARGIN - 40.0,
        );
        egui::Area::new(egui::Id::unique("zalor-video-mini"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                ui.painter().rect_filled(rect, 8.0, Color32::from_gray(18));
                match &self.remote.handle {
                    Some(tex) => {
                        egui::Image::from_texture(tex)
                            .corner_radius(CornerRadius::same(8))
                            .paint_at(ui, rect);
                    }
                    None => {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("{}\n{}", call.peer_name, call_bar::status_text(call, now)),
                            theme::semibold(13.0),
                            Color32::WHITE,
                        );
                    }
                }
                if response.on_hover_text(t("call.open_video")).clicked() {
                    self.minimized = false;
                }
            });
    }
}

/// The peer's avatar, name and state where its picture would be.
fn peer_placeholder(ui: &Ui, model: &State, stage: Rect, bottom: f32, call: &Call, now: Timestamp) {
    let area = Rect::from_min_max(stage.min, pos2(stage.max.x, bottom));
    let size = (area.height() * 0.25).clamp(48.0, 120.0);
    let center = area.center() - vec2(0.0, size * 0.4);
    avatar::Avatar::new(&call.peer_name, call.peer.as_str())
        .url(call_bar::peer_picture(model, call))
        .paint(ui, model, center, size);
    let mut line = call_bar::status_text(call, now);
    if call.phase == CallPhase::Connected && !call.peer_camera_on {
        line = format!("{line} · {}", t("call.peer_camera_off"));
    }
    let painter = ui.painter();
    painter.text(
        center + vec2(0.0, size * 0.5 + 18.0),
        egui::Align2::CENTER_CENTER,
        &call.peer_name,
        theme::semibold(18.0),
        Color32::WHITE,
    );
    painter.text(
        center + vec2(0.0, size * 0.5 + 42.0),
        egui::Align2::CENTER_CENTER,
        line,
        egui::FontId::proportional(14.0),
        Color32::from_gray(200),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_layout_fits_and_keeps_the_pip_clear_of_the_controls() {
        for size in [vec2(1280.0, 720.0), vec2(800.0, 600.0), vec2(360.0, 640.0)] {
            let stage = Rect::from_min_size(pos2(0.0, 44.0), size);
            let l = layout(stage, Some(vec2(640.0, 360.0)), Some(vec2(640.0, 480.0)));
            let remote = l.remote.unwrap();
            let pip = l.pip.unwrap();
            assert!(stage.contains_rect(remote), "{size:?}");
            assert!(remote.max.y <= l.controls.min.y + 0.5);
            // 16:9 kept.
            assert!((remote.width() / remote.height() - 16.0 / 9.0).abs() < 0.01);
            // Touches the area on one axis (fitted, not shrunk further).
            assert!(
                (remote.width() - stage.width()).abs() < 0.5
                    || (remote.height() - (l.controls.min.y - stage.min.y)).abs() < 0.5
            );
            assert!(stage.contains_rect(pip));
            assert!(pip.max.y <= l.controls.min.y);
            assert!((pip.width() / pip.height() - 4.0 / 3.0).abs() < 0.01);
            assert!(
                pip.width() <= PIP_MAX
                    && pip.height() <= (l.controls.min.y - stage.min.y) * 0.4 + 0.5
            );
            assert!((l.controls.height() - CONTROLS_HEIGHT).abs() < 0.01);
        }
        let l = layout(
            Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0)),
            None,
            None,
        );
        assert!(l.remote.is_none() && l.pip.is_none());
    }

    use egui::Pos2;
}
