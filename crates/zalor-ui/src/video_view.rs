//! The call stage. A 1-1 video call: the peer's camera filling the stage, our camera as a
//! picture-in-picture in the corner. A group call (voice or video): a grid of tiles, us first,
//! each with the member's picture or avatar, name, muted microphone and a green ring while they
//! speak. Below, a control row (camera, mute, share screen, hang up / leave, back to the chats,
//! full screen); while we share a screen, a "you are sharing" line with a stop button on top.
//! Minimized, the chats come back and the call floats in a small corner window that opens it
//! again.
//!
//! The pictures come from the [`VideoFeed`] already converted to RGBA by the media threads; this
//! only uploads a texture when a picture's generation changed. While a camera is off (or nothing
//! arrived yet) the avatar and name show instead.

use std::collections::HashMap;

use crate::i18n::{t, tf};
use egui::{
    Color32, ColorImage, CornerRadius, Rect, RichText, Sense, TextureHandle, TextureOptions, Ui,
    Vec2, pos2, vec2,
};
use zalor_model::{
    Call, CallMember, CallMemberState, CallPhase, GroupCall, ScreenSource, State, Timestamp,
    VideoFeed, VideoSource,
};

use crate::call_bar::{self, CallAction, RED, filled};
use crate::{avatar, icons, modal, theme};

/// Height of the control row at the bottom of the stage.
pub const CONTROLS_HEIGHT: f32 = 64.0;
const MARGIN: f32 = 16.0;
const PIP_MIN: f32 = 96.0;
const PIP_MAX: f32 = 280.0;
/// Space between group call tiles.
const GAP: f32 = 8.0;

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

/// Lays out `n` equal tiles (16:9) in `area`: as many columns as the square root rounded up,
/// centred, with `GAP` between them. Empty for `n == 0`.
#[allow(clippy::cast_precision_loss)] // a handful of tiles
pub fn grid_layout(area: Rect, n: usize) -> Vec<Rect> {
    if n == 0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return Vec::new();
    }
    // The column count that gives the biggest 16:9 tiles.
    let mut best = (1usize, 0.0f32);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let w = (area.width() - GAP * (cols as f32 - 1.0)) / cols as f32;
        let h = (area.height() - GAP * (rows as f32 - 1.0)) / rows as f32;
        let tile_w = w.min(h * 16.0 / 9.0).max(0.0);
        if tile_w > best.1 {
            best = (cols, tile_w);
        }
    }
    let (cols, tile_w) = best;
    let rows = n.div_ceil(cols);
    let tile = vec2(tile_w, tile_w * 9.0 / 16.0);
    let total_h = tile.y * rows as f32 + GAP * (rows as f32 - 1.0);
    let top = area.center().y - total_h / 2.0;
    (0..n)
        .map(|i| {
            let (r, c) = (i / cols, i % cols);
            let in_row = if r + 1 == rows { n - r * cols } else { cols };
            let row_w = tile.x * in_row as f32 + GAP * (in_row as f32 - 1.0);
            let left = area.center().x - row_w / 2.0;
            Rect::from_min_size(
                pos2(
                    left + c as f32 * (tile.x + GAP),
                    top + r as f32 * (tile.y + GAP),
                ),
                tile,
            )
        })
        .collect()
}

/// One big tile (the second of the `n`, the speaker) above a strip of the others, us first.
#[allow(clippy::cast_precision_loss)] // a handful of tiles
pub fn speaker_layout(area: Rect, n: usize) -> Vec<Rect> {
    if n < 3 {
        return grid_layout(area, n);
    }
    let strip_h = (area.height() * 0.25).min(140.0);
    let main = Rect::from_min_max(area.min, pos2(area.max.x, area.max.y - strip_h - GAP));
    let strip = Rect::from_min_max(pos2(area.min.x, area.max.y - strip_h), area.max);
    let small = grid_row(strip, n - 1);
    let big = grid_layout(main, 1);
    let mut out = Vec::with_capacity(n);
    out.extend(small.first());
    out.extend(big);
    out.extend(small.iter().skip(1));
    out
}

/// `n` 16:9 tiles in one row, centred in `area`.
#[allow(clippy::cast_precision_loss)] // a handful of tiles
fn grid_row(area: Rect, n: usize) -> Vec<Rect> {
    let count = n.max(1) as f32;
    let w = ((area.width() - GAP * (count - 1.0)) / count).min(area.height() * 16.0 / 9.0);
    let total = w * count + GAP * (count - 1.0);
    (0..n)
        .map(|i| {
            Rect::from_min_size(
                pos2(
                    area.center().x - total / 2.0 + i as f32 * (w + GAP),
                    area.center().y - w * 9.0 / 32.0,
                ),
                vec2(w, w * 9.0 / 16.0),
            )
        })
        .collect()
}

/// The monitors and windows the screen share picker offers.
#[cfg(all(
    feature = "screenshot",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
pub fn screen_sources() -> Vec<ScreenSource> {
    let mut out = Vec::new();
    if let Ok(monitors) = xcap::Monitor::all() {
        for (i, m) in monitors.iter().enumerate() {
            let Ok(id) = m.id() else { continue };
            let name = m
                .friendly_name()
                .or_else(|_| m.name())
                .unwrap_or_else(|_| tf("call.screen_n", &[("n", &(i + 1).to_string())]));
            out.push(ScreenSource::Monitor { id, name });
        }
    }
    if let Ok(windows) = xcap::Window::all() {
        for w in windows {
            if w.is_minimized().unwrap_or(false) {
                continue;
            }
            let (Ok(id), Ok(title)) = (w.id(), w.title()) else {
                continue;
            };
            if !title.trim().is_empty() {
                out.push(ScreenSource::Window { id, title });
            }
        }
    }
    out
}

/// No screen capture in this build: nothing to share.
#[cfg(not(all(
    feature = "screenshot",
    not(any(target_arch = "wasm32", target_os = "android"))
)))]
pub fn screen_sources() -> Vec<ScreenSource> {
    Vec::new()
}

/// The video call's view state: textures, minimized, full screen, the share picker.
pub struct VideoView {
    remote: Tex,
    local: Tex,
    /// Group call members' pictures, by media UID.
    members: HashMap<u32, Tex>,
    minimized: bool,
    fullscreen: bool,
    /// Group calls: one big speaker instead of the grid. 1-1 video: the two side by side.
    alt_view: bool,
    /// The member who spoke last (the speaker view's big tile).
    focus: Option<u32>,
    /// The call the state belongs to (a new call opens un-minimized).
    call_id: Option<u32>,
    /// The screen share picker, open, with what it offers.
    picker: Option<Vec<ScreenSource>>,
    /// What we share (for the "you are sharing" line).
    shared: Option<ScreenSource>,
    /// Lists what can be shared ([`screen_sources`]; tests put their own).
    pub sources: fn() -> Vec<ScreenSource>,
}

impl Default for VideoView {
    fn default() -> Self {
        Self {
            remote: Tex::default(),
            local: Tex::default(),
            members: HashMap::new(),
            minimized: false,
            fullscreen: false,
            alt_view: false,
            focus: None,
            call_id: None,
            picker: None,
            shared: None,
            sources: screen_sources,
        }
    }
}

impl VideoView {
    /// Whether `call` is shown on the stage: video calls and every group call (its grid).
    pub fn staged(call: &Call) -> bool {
        call.video || call.group.is_some()
    }

    /// Whether the stage takes the window for `call` (past the incoming prompt, not
    /// minimized).
    pub fn takes_window(&self, call: Option<&Call>) -> bool {
        call.is_some_and(|c| Self::staged(c) && c.phase != CallPhase::Incoming) && !self.minimized
    }

    /// Our camera's picture (the incoming prompt's preview).
    pub fn preview(&self) -> Option<&TextureHandle> {
        self.local.handle.as_ref()
    }

    /// The uploaded pictures' sizes (remote, local).
    #[cfg(test)]
    pub fn texture_sizes(&self) -> (Option<Vec2>, Option<Vec2>) {
        (self.remote.size(), self.local.size())
    }

    /// The members whose picture is uploaded.
    #[cfg(test)]
    pub fn member_textures(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self
            .members
            .iter()
            .filter(|(_, t)| t.handle.is_some())
            .map(|(k, _)| *k)
            .collect();
        v.sort_unstable();
        v
    }

    /// Keeps the textures current and drops them when there is no call on the stage.
    pub fn sync(&mut self, ctx: &egui::Context, call: Option<&Call>, feed: &VideoFeed) {
        let staged = call.filter(|c| Self::staged(c));
        let id = staged.and_then(|c| c.call_id);
        if id != self.call_id {
            self.call_id = id;
            self.minimized = false;
            self.alt_view = false;
            self.focus = None;
            self.picker = None;
        }
        let Some(call) = staged else {
            if self.fullscreen {
                self.fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            self.remote = Tex::default();
            self.local = Tex::default();
            self.members.clear();
            self.shared = None;
            return;
        };
        if !call.sharing {
            self.shared = None;
        }
        self.local
            .update(ctx, "zalor-video-local", feed, VideoSource::Local);
        if !call.camera_on && !call.sharing {
            self.local.handle = None;
        }
        if let Some(g) = &call.group {
            if let Some(m) = g.tiles().find(|m| m.speaking && m.uid != 0) {
                self.focus = Some(m.uid);
            }
            self.remote = Tex::default();
            self.members
                .retain(|uid, _| g.tiles().any(|m| m.uid == *uid));
            for m in g.tiles().filter(|m| m.uid != 0) {
                let tex = self.members.entry(m.uid).or_default();
                tex.update(
                    ctx,
                    &format!("zalor-video-member-{}", m.uid),
                    feed,
                    VideoSource::Member(m.uid),
                );
                if !m.camera_on || m.state != CallMemberState::InCall {
                    tex.handle = None;
                }
            }
            return;
        }
        self.remote
            .update(ctx, "zalor-video-remote", feed, VideoSource::Remote);
        if !call.peer_camera_on {
            // Its last (frozen) picture would mislead; the avatar shows instead.
            self.remote.handle = None;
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
        let controls = Rect::from_min_max(
            pos2(
                stage.min.x,
                (stage.max.y - CONTROLS_HEIGHT).max(stage.min.y),
            ),
            stage.max,
        );
        let mut action = None;
        if let Some(g) = &call.group {
            let area =
                Rect::from_min_max(stage.min, pos2(stage.max.x, controls.min.y)).shrink(MARGIN);
            action = self.grid(ui, model, call, g, area, now);
        } else if self.alt_view && self.remote.handle.is_some() && self.local.handle.is_some() {
            let area = Rect::from_min_max(stage.min, pos2(stage.max.x, controls.min.y));
            let half = (area.width() - GAP) / 2.0;
            for (i, tex) in [&self.remote, &self.local].iter().enumerate() {
                let Some(tex) = &tex.handle else { continue };
                #[expect(clippy::cast_precision_loss, reason = "two halves")]
                let left = area.min.x + i as f32 * (half + GAP);
                let into = Rect::from_min_size(pos2(left, area.min.y), vec2(half, area.height()));
                let size = tex.size_vec2();
                let k = (into.width() / size.x.max(1.0)).min(into.height() / size.y.max(1.0));
                egui::Image::from_texture(tex)
                    .paint_at(ui, Rect::from_center_size(into.center(), size * k));
            }
        } else {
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
                // Where there is a front and a back camera, a tap on our picture switches.
                if let Some(c) = crate::platform_call::call_controls()
                    && ui
                        .interact(rect, ui.scope_id().with("flip"), Sense::click())
                        .clicked()
                {
                    (c.flip_camera)();
                }
            }
        }
        if call.sharing {
            action = action.or(self.sharing_line(ui, stage));
        }
        action = action.or(self.view_buttons(ui, stage, call));
        action = action.or(self.controls(ui, controls, call));
        action.or(self.picker(ui.ctx()))
    }

    /// The group call grid: us and every member still there, with their picture or avatar,
    /// name, microphone state and a ring while they speak.
    #[allow(clippy::single_match_else, clippy::too_many_lines)] // picture or avatar
    fn grid(
        &self,
        ui: &mut Ui,
        model: &State,
        call: &Call,
        g: &GroupCall,
        area: Rect,
        now: Timestamp,
    ) -> Option<CallAction> {
        let mut action = None;
        let mut members: Vec<&CallMember> = g.tiles().collect();
        let rects = if self.alt_view && !members.is_empty() {
            // The speaker goes first after us, and takes the big tile.
            if let Some(i) = members.iter().position(|m| Some(m.uid) == self.focus) {
                members.swap(0, i);
            }
            speaker_layout(area, members.len() + 1)
        } else {
            grid_layout(area, members.len() + 1)
        };
        // Right-click a member to mute them here only.
        for (m, rect) in members.iter().zip(rects.iter().skip(1)) {
            if m.uid == 0 {
                continue;
            }
            let silenced = g.silenced.contains(&m.uid);
            ui.interact(
                *rect,
                ui.scope_id().with(("member", m.uid)),
                egui::Sense::click(),
            )
            .context_menu(|ui| {
                let label = if silenced {
                    t("group_call.unsilence")
                } else {
                    t("group_call.silence")
                };
                if ui.button(label).clicked() {
                    action = Some(CallAction::Silence {
                        uid: m.uid,
                        on: !silenced,
                    });
                    ui.close();
                }
            });
        }
        let painter = ui.painter();
        let me = model.account();
        for (i, rect) in rects.iter().enumerate() {
            painter.rect_filled(*rect, 8.0, Color32::from_gray(38));
            let (name, tex, muted, speaking, state, user, url) = if i == 0 {
                (
                    t("group_call.you").to_owned(),
                    self.local.handle.as_ref(),
                    call.muted,
                    false,
                    CallMemberState::InCall,
                    me.map(|a| a.user_id.as_str().to_owned())
                        .unwrap_or_default(),
                    me.and_then(|a| a.avatar_url.as_deref()),
                )
            } else {
                let m = members[i - 1];
                let name = if m.name.is_empty() {
                    t("group_call.member").to_owned()
                } else {
                    m.name.clone()
                };
                (
                    name,
                    self.members.get(&m.uid).and_then(|t| t.handle.as_ref()),
                    m.muted,
                    m.speaking,
                    m.state,
                    m.user
                        .as_ref()
                        .map_or_else(|| m.uid.to_string(), |u| u.as_str().to_owned()),
                    m.avatar_url.as_deref(),
                )
            };
            match tex {
                Some(tex) => {
                    let size = tex.size_vec2();
                    let k = (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
                    let r = Rect::from_center_size(rect.center(), size * k);
                    egui::Image::from_texture(tex)
                        .corner_radius(CornerRadius::same(8))
                        .paint_at(ui, r);
                }
                None => {
                    let d = (rect.height() * 0.4).clamp(32.0, 96.0);
                    avatar::Avatar::new(&name, &user).url(url).paint(
                        ui,
                        model,
                        rect.center() - vec2(0.0, 8.0),
                        d,
                    );
                }
            }
            let mut label = name;
            if muted {
                label = format!("{} {label}", icons::MICROPHONE_SLASH);
            }
            if i > 0 && g.silenced.contains(&members[i - 1].uid) {
                label = format!("{} {label}", icons::SPEAKER_X);
            }
            match state {
                CallMemberState::Calling => {
                    label = tf("group_call.member_calling", &[("name", &label)]);
                }
                CallMemberState::Ringing => {
                    label = tf("group_call.member_ringing", &[("name", &label)]);
                }
                _ => {}
            }
            painter.text(
                rect.left_bottom() + vec2(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                label,
                theme::semibold(13.0),
                Color32::WHITE,
            );
            if speaking {
                painter.rect_stroke(
                    *rect,
                    8.0,
                    egui::Stroke::new(3.0, call_bar::GREEN),
                    egui::StrokeKind::Inside,
                );
            }
        }
        // The state line on top: the group and how long.
        painter.text(
            area.center_top() + vec2(0.0, -MARGIN / 2.0),
            egui::Align2::CENTER_TOP,
            format!("{} · {}", g.title, call_bar::status_text(call, now)),
            egui::FontId::proportional(13.0),
            Color32::from_gray(200),
        );
        action
    }

    /// The view switch and the snapshot button, at the top right of a connected call.
    fn view_buttons(&mut self, ui: &mut Ui, stage: Rect, call: &Call) -> Option<CallAction> {
        if call.phase != CallPhase::Connected || stage.width() < 560.0 {
            return None;
        }
        let group = call.group.is_some();
        let pictures = self.remote.handle.is_some();
        if !group && !pictures {
            return None;
        }
        let rect = Rect::from_min_max(
            pos2(stage.max.x - 300.0, stage.min.y + MARGIN),
            pos2(stage.max.x - MARGIN, stage.min.y + MARGIN + 28.0),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let grey = Color32::from_white_alpha(40);
        let button = |label: &str| filled(label, grey).min_size(vec2(96.0, 26.0));
        let label = match (group, self.alt_view) {
            (true, false) => t("call.view_speaker"),
            (true, true) => t("call.view_grid"),
            (false, false) => t("call.view_split"),
            (false, true) => t("call.view_full"),
        };
        if child.add(button(label)).clicked() {
            self.alt_view = !self.alt_view;
        }
        (!group && child.add(button(t("call.snapshot"))).clicked()).then_some(CallAction::Snapshot)
    }

    /// "You are sharing …" at the top of the stage, with a stop button.
    fn sharing_line(&mut self, ui: &mut Ui, stage: Rect) -> Option<CallAction> {
        let what = self.shared.as_ref().map_or_else(
            || t("call.your_screen").to_owned(),
            |s| s.label().to_owned(),
        );
        let rect = Rect::from_center_size(
            pos2(stage.center().x, stage.min.y + 26.0),
            vec2(stage.width().min(520.0), 36.0),
        );
        ui.painter()
            .rect_filled(rect, 18.0, Color32::from_rgb(0xd9, 0x77, 0x06));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(14.0, 2.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.label(
            RichText::new(tf("call.sharing", &[("what", &what)]))
                .color(Color32::WHITE)
                .font(theme::semibold(13.0)),
        );
        let mut action = None;
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(filled(t("call.stop_sharing"), RED).min_size(vec2(96.0, 26.0)))
                .clicked()
            {
                action = Some(CallAction::ShareScreen(None));
            }
        });
        action
    }

    #[allow(clippy::too_many_lines)] // one row of buttons
    fn controls(&mut self, ui: &mut Ui, rect: Rect, call: &Call) -> Option<CallAction> {
        let mut action = None;
        let inner = rect.shrink2(vec2(MARGIN, 12.0));
        // A narrow window keeps four smaller buttons (no full screen, no sharing, no hold).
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
        // Android cannot share its screen yet: that needs MediaProjection.
        let share = !cfg!(target_os = "android")
            && call.video
            && call.phase == CallPhase::Connected
            && !narrow;
        let add = call.group.is_some() && call.phase == CallPhase::Connected && !narrow;
        let hold = call.group.is_none() && call.phase == CallPhase::Connected && !narrow;
        let count = 3.0
            + f32::from(u8::from(add))
            + f32::from(u8::from(call.video))
            + f32::from(u8::from(!narrow))
            + f32::from(u8::from(share))
            + f32::from(u8::from(hold));
        let total = count * (min_width + 8.0) + (count - 1.0) * gap;
        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
        if call.video {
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
        if hold {
            let label = if call.held {
                t("call.resume")
            } else {
                t("call.hold")
            };
            if ui.add(button(label, grey)).clicked() {
                action = Some(CallAction::Hold(!call.held));
            }
        }
        if share {
            if call.sharing {
                if ui.add(button(t("call.stop_sharing"), grey)).clicked() {
                    action = Some(CallAction::ShareScreen(None));
                }
            } else if ui
                .add(button(t("call.share_screen"), grey))
                .on_hover_text(t("call.share_screen_tip"))
                .clicked()
            {
                self.picker = Some((self.sources)());
            }
        }
        if add && ui.add(button(t("group_call.add"), grey)).clicked() {
            action = Some(CallAction::OpenAddMembers);
        }
        let leave = if call.group.is_some() {
            t("group_call.leave")
        } else {
            t("call.hang_up")
        };
        if call.phase != CallPhase::Ending && ui.add(button(leave, RED)).clicked() {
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

    /// The screen share picker: the screens, then the windows.
    fn picker(&mut self, ctx: &egui::Context) -> Option<CallAction> {
        let sources = self.picker.clone()?;
        let mut action = None;
        let mut close = false;
        modal::show(
            ctx,
            "zalor-share-picker",
            t("call.share_title"),
            420.0,
            true,
            |ui| {
                let p = theme::palette(ui);
                ui.add_space(8.0);
                if sources.is_empty() {
                    ui.label(RichText::new(t("call.share_nothing")).color(p.text_secondary));
                }
                for (heading, monitors) in [
                    (t("call.share_screens"), true),
                    (t("call.share_windows"), false),
                ] {
                    let items: Vec<&ScreenSource> = sources
                        .iter()
                        .filter(|s| matches!(s, ScreenSource::Monitor { .. }) == monitors)
                        .collect();
                    if items.is_empty() {
                        continue;
                    }
                    ui.label(
                        RichText::new(heading)
                            .font(theme::semibold(14.0))
                            .color(p.text),
                    );
                    for s in items {
                        if ui
                            .add(
                                egui::Button::new(s.label())
                                    .min_size(vec2(ui.available_width(), 30.0)),
                            )
                            .clicked()
                        {
                            self.shared = Some(s.clone());
                            action = Some(CallAction::ShareScreen(Some(s.clone())));
                            close = true;
                        }
                    }
                    ui.add_space(8.0);
                }
                if ui.button(t("common.cancel")).clicked() {
                    close = true;
                }
                ui.add_space(8.0);
            },
        );
        if close {
            self.picker = None;
        }
        action
    }

    /// Minimized: the peer's picture (or name) in a small window in the bottom-right corner;
    /// a click opens the call again.
    pub fn show_mini(&mut self, ctx: &egui::Context, call: &Call, now: Timestamp) {
        let screen = ctx.content_rect();
        let width = (screen.width() * 0.22).clamp(140.0, 240.0);
        let picture = if call.group.is_some() {
            None
        } else {
            self.remote.handle.as_ref()
        };
        let size = picture.map_or(vec2(width, width * 9.0 / 16.0), |t| {
            let s = t.size_vec2();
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
                match picture {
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
                if response.on_hover_text(t("call.open_call")).clicked() {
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
