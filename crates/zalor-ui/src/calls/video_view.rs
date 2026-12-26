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

mod stage;
use crate::calls::pop_out::{self, PopOut};
use crate::calls::seats::{self, Seats};
use crate::components::button::Button;
use crate::components::{dialog, menu, menu_body};
use crate::tokens::{overlay, status};
use crate::tokens::{pad, radius, space, text};
use stage::{Control, Tex, control_button, inline, overflow_menu, platform_switch};
pub use stage::{grid_layout, layout, screen_sources, speaker_layout};
use std::collections::HashMap;

use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use egui::{
    Color32, ColorImage, CornerRadius, Rect, RichText, Sense, TextureHandle, TextureOptions, Ui,
    Vec2, pos2, vec2,
};
use zalor_model::{
    Call, CallLink, CallMember, CallMemberState, CallPhase, GroupCall, ScreenSource, State,
    Timestamp, VideoFeed, VideoSource,
};

use crate::call_bar::{self, CallAction, filled};
use crate::calls::call_controls;
use crate::components::icon_button::IconButton;
use crate::{avatar, icons, input_mode, modal, theme};

/// Height of the control row at the bottom of the stage.
pub const CONTROLS_HEIGHT: f32 = 64.0;
const MARGIN: f32 = 16.0;
const PIP_MIN: f32 = 96.0;
const PIP_MAX: f32 = 280.0;
/// Space between group call tiles.
const GAP: f32 = 8.0;
/// Below this width of the stage the view switch and snapshot move into the control row, and
/// below this width of the row its buttons shrink.
const NARROW: f32 = 560.0;

/// How tall the "you are sharing" line is.
fn sharing_height(ctx: &egui::Context) -> f32 {
    (input_mode::target(ctx, 26.0) + 4.0).max(36.0)
}

/// The font of the group call's name and time.
fn title_font() -> egui::FontId {
    crate::theme::regular(text::SMALL)
}

/// The video call's view state: textures, minimized, full screen, the share picker.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of one view"
)]
pub struct VideoView {
    remote: Tex,
    local: Tex,
    /// Group call members' pictures, by media UID.
    members: HashMap<u32, Tex>,
    minimized: bool,
    /// The call is in its own small window ([`crate::calls::pop_out`]).
    popped: bool,
    popped_call: Option<u32>,
    /// Whether the chat was hidden when the small window was opened: asked for knowing that,
    /// its picture shows.
    popped_hidden: Option<bool>,
    fullscreen: bool,
    /// Group calls: one big speaker instead of the grid. 1-1 video: the two side by side.
    alt_view: bool,
    /// The member who spoke last (the speaker view's big tile).
    focus: Option<u32>,
    /// The call the state belongs to (a new call opens un-minimized).
    call_id: Option<u32>,
    /// Whether this platform has a second window (set as the controls are drawn).
    can_pop_out: bool,
    /// The screen share picker, open, with what it offers.
    picker: Option<Vec<ScreenSource>>,
    /// What we share (for the "you are sharing" line).
    shared: Option<ScreenSource>,
    /// The group tiles' widths as last drawn, and whether they are still to be told.
    tile_widths: Vec<(u32, u32)>,
    widths_changed: bool,
    /// Who has a tile in a big group call.
    seats: Seats,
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
            popped: false,
            popped_call: None,
            popped_hidden: None,
            fullscreen: false,
            alt_view: false,
            focus: None,
            call_id: None,
            can_pop_out: false,
            picker: None,
            shared: None,
            tile_widths: Vec::new(),
            widths_changed: false,
            seats: Seats::default(),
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

    /// Gives the window back to the chats, as the "back to the chats" button does; the call
    /// goes on.
    pub fn leave_window(&mut self, ctx: &egui::Context) {
        self.minimized = true;
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    /// Moves the call to its own small window and gives the main window back to the chats.
    pub fn pop_out(&mut self, call: &Call) {
        self.popped = true;
        self.popped_call = call.call_id;
        self.popped_hidden = None;
    }

    /// Whether the small window is what shows the call.
    pub fn popped(&self) -> bool {
        self.popped
    }

    /// The whole screen in picture in picture: the call and nothing else. `private` (the app
    /// is locked, or the chat is hidden) says neither who nor shows their picture.
    pub fn show_picture_in_picture(
        &mut self,
        ui: &mut Ui,
        call: &Call,
        now: Timestamp,
        private: bool,
    ) {
        let mut call = call.clone();
        let mut picture = self.small_picture(&call);
        if private {
            "Zalo".clone_into(&mut call.peer_name);
            call.group = None;
            picture = None;
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(overlay::STAGE)
                    .inner_margin(pad::XS),
            )
            .show(ui, |ui| pop_out::picture_only(ui, &call, now, picture));
    }

    /// The picture a small window shows: the peer's, or the last speaker's.
    fn small_picture(&self, call: &Call) -> Option<&TextureHandle> {
        match &call.group {
            Some(_) => self
                .focus
                .and_then(|uid| self.members.get(&uid))
                .and_then(|t| t.handle.as_ref()),
            None => self.remote.handle.as_ref(),
        }
    }

    /// The small window, while the call is popped out. Returns what was asked there;
    /// [`PopOut::Close`] asks for the main window back.
    /// `hidden` is whether the call's chat is hidden.
    pub fn show_pop_out(
        &mut self,
        ctx: &egui::Context,
        call: &Call,
        now: Timestamp,
        hidden: bool,
    ) -> PopOut {
        if !self.popped || call.phase == CallPhase::Incoming {
            return PopOut::Stay;
        }
        if !self.minimized {
            self.leave_window(ctx);
        }
        let opened_hidden = *self.popped_hidden.get_or_insert(hidden);
        let picture = (!hidden || opened_hidden)
            .then(|| self.small_picture(call))
            .flatten();
        let out = pop_out::show(ctx, call, now, picture);
        if matches!(out, PopOut::Close) {
            self.popped = false;
            self.minimized = false;
        }
        out
    }

    /// Whether what is shared can show our own window: a whole screen, or zalor itself.
    pub(crate) fn shares_us(&self) -> bool {
        match &self.shared {
            Some(ScreenSource::Window { title, .. }) => title.to_lowercase().contains("zalor"),
            _ => true,
        }
    }

    /// A new call is told its tiles' widths again.
    pub(crate) fn forget_tile_widths(&mut self) {
        self.tile_widths.clear();
        self.widths_changed = false;
    }

    /// The group tiles' new widths, to ask for pictures that fit them.
    pub(crate) fn take_tile_widths(&mut self) -> Option<Vec<(u32, u32)>> {
        std::mem::take(&mut self.widths_changed).then(|| self.tile_widths.clone())
    }

    /// Our camera is shown as in a mirror; a shared screen is not.
    fn local_uv(call: &Call) -> Rect {
        let flip = !call.sharing;
        let (left, right) = if flip { (1.0, 0.0) } else { (0.0, 1.0) };
        Rect::from_min_max(pos2(left, 0.0), pos2(right, 1.0))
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
        // The small window belongs to one call. One popped out while still dialing gets its id
        // afterwards.
        match call {
            Some(c) if self.popped && self.popped_call.is_none() => self.popped_call = c.call_id,
            Some(c) if c.call_id == self.popped_call => {}
            _ => self.popped = false,
        }
        let staged = call.filter(|c| Self::staged(c));
        let id = staged.and_then(|c| c.call_id);
        if id != self.call_id {
            self.call_id = id;
            self.minimized = false;
            self.alt_view = false;
            self.focus = None;
            self.picker = None;
            self.seats.clear();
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
        // With the stage put away, no member's picture is on screen.
        if call.group.is_some() && self.minimized && !self.popped && !self.tile_widths.is_empty() {
            self.tile_widths.clear();
            self.widths_changed = true;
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
        ui.painter().rect_filled(stage, 0.0, overlay::STAGE);
        let controls = Rect::from_min_max(
            pos2(
                stage.min.x,
                (stage.max.y - CONTROLS_HEIGHT).max(stage.min.y),
            ),
            stage.max,
        );
        // Half open on a table, the pictures stay above the fold and the buttons lie below it.
        let floor = video_floor(crate::layout::table(ui.ctx()), stage, controls.min.y);
        // What is at the top, one under the other: the sharing line, then the view buttons with
        // the group's name beside them.
        let top = if call.sharing {
            stage.min.y + 8.0 + sharing_height(ui.ctx()) + space::M
        } else {
            stage.min.y + MARGIN
        };
        let (mut action, views) = self.view_buttons(ui, stage, top, call);
        if let Some(g) = &call.group {
            let title_height = ui.fonts_mut(|f| f.row_height(&title_font()));
            // Without buttons beside it, the name sits closer to the edge.
            let line_top = match views {
                Some(_) => top,
                None if call.sharing => top,
                None => stage.min.y + space::M,
            };
            let line = Rect::from_min_max(
                pos2(stage.min.x + MARGIN, line_top),
                pos2(
                    views.map_or(stage.max.x - MARGIN, |v| v.min.x - space::M),
                    views.map_or(line_top + title_height, |v| v.max.y),
                ),
            );
            let area = Rect::from_min_max(
                pos2(stage.min.x + MARGIN, line.max.y + space::M),
                pos2(stage.max.x - MARGIN, floor - MARGIN),
            );
            action = action.or(self.grid(ui, model, call, g, line, area, now));
        } else if self.alt_view && self.remote.handle.is_some() && self.local.handle.is_some() {
            let area = Rect::from_min_max(stage.min, pos2(stage.max.x, floor));
            let half = (area.width() - GAP) / 2.0;
            for (i, tex) in [&self.remote, &self.local].iter().enumerate() {
                let Some(tex) = &tex.handle else { continue };
                #[expect(clippy::cast_precision_loss, reason = "two halves")]
                let left = area.min.x + i as f32 * (half + GAP);
                let into = Rect::from_min_size(pos2(left, area.min.y), vec2(half, area.height()));
                let size = tex.size_vec2();
                let k = (into.width() / size.x.max(1.0)).min(into.height() / size.y.max(1.0));
                let image = egui::Image::from_texture(tex);
                let image = if i == 1 {
                    image.uv(Self::local_uv(call))
                } else {
                    image
                };
                image.paint_at(ui, Rect::from_center_size(into.center(), size * k));
            }
        } else {
            let upper = Rect::from_min_max(stage.min, pos2(stage.max.x, floor + CONTROLS_HEIGHT));
            let l = layout(upper, self.remote.size(), self.local.size());
            match (&self.remote.handle, l.remote) {
                (Some(tex), Some(rect)) => {
                    egui::Image::from_texture(tex).paint_at(ui, rect);
                }
                _ => peer_placeholder(ui, model, stage, l.controls.min.y, call, now),
            }
            if let (Some(tex), Some(rect)) = (&self.local.handle, l.pip) {
                egui::Image::from_texture(tex)
                    .uv(Self::local_uv(call))
                    .corner_radius(CornerRadius::same(radius::CARD))
                    .paint_at(ui, rect);
                ui.painter().rect_stroke(
                    rect,
                    radius::CARD,
                    egui::Stroke::new(1.5, overlay::OUTLINE),
                    egui::StrokeKind::Outside,
                );
                // Where there is a front and a back camera, a tap on our picture switches.
                if let Some(c) = call_controls() {
                    let flip = ui.interact(rect, ui.scope_id().with("flip"), Sense::click());
                    crate::components::named(&flip, || t("call.flip_camera").to_owned());
                    if flip.clicked() {
                        (c.flip_camera)();
                    }
                }
            }
        }
        if self.remote.handle.is_some() && call.group.is_none() {
            connection_pill(ui, floor, call);
        }
        if call.sharing {
            action = action.or(self.sharing_line(ui, stage));
        }
        action = action.or(self.controls(ui, controls, call));
        action.or(self.picker(ui.ctx()))
    }

    /// The group call grid: us and every member still there, with their picture or avatar,
    /// name, microphone state and a ring while they speak.
    #[allow(clippy::single_match_else, clippy::too_many_lines)] // picture or avatar
    #[expect(
        clippy::too_many_arguments,
        reason = "the call and where its two parts go"
    )]
    fn grid(
        &mut self,
        ui: &mut Ui,
        model: &State,
        call: &Call,
        g: &GroupCall,
        line: Rect,
        area: Rect,
        now: Timestamp,
    ) -> Option<CallAction> {
        let mut action = None;
        let everyone: Vec<&CallMember> = g.tiles().collect();
        let room = if self.alt_view {
            // The big tile and a strip of small ones.
            seats::capacity(vec2(area.width(), 0.0), GAP).clamp(3, 7)
        } else {
            seats::capacity(area.size(), GAP)
        };
        // A small group is shown whole, whatever the screen. Else ours takes one tile, and
        // the one that names those left out another.
        let room = if everyone.len() < seats::SMALL_GROUP {
            everyone.len()
        } else if everyone.len() < room {
            room - 1
        } else {
            room.saturating_sub(2).max(1)
        };
        let mut members = self.seats.arrange(&everyone, room, self.focus);
        let hidden: Vec<&CallMember> = everyone
            .iter()
            .copied()
            .filter(|m| {
                !members
                    .iter()
                    .any(|s| seats::seat_of(s) == seats::seat_of(m))
            })
            .collect();
        let tiles = members.len() + 1 + usize::from(!hidden.is_empty());
        let rects = if self.alt_view && !members.is_empty() {
            // The speaker goes first after us, and takes the big tile.
            if let Some(i) = members.iter().position(|m| Some(m.uid) == self.focus) {
                members.swap(0, i);
            }
            speaker_layout(area, tiles)
        } else {
            grid_layout(area, tiles)
        };
        // The pictures asked for follow the tiles' sizes, in steps so that resizing a window
        // does not ask at every pixel.
        let ppp = ui.ctx().pixels_per_point();
        let mut widths: Vec<(u32, u32)> = members
            .iter()
            .zip(rects.iter().skip(1))
            .filter(|(m, _)| m.uid != 0 && m.camera_on)
            .map(|(m, r)| {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a tile's width in pixels"
                )]
                let px = (r.width() * ppp).max(0.0) as u32;
                (m.uid, px.div_ceil(160) * 160)
            })
            .collect();
        if let Some(i) = widths.iter().position(|w| Some(w.0) == self.focus) {
            widths[..=i].rotate_right(1);
        }
        if widths != self.tile_widths {
            self.tile_widths = widths;
            self.widths_changed = true;
        }
        // Right-click a member to mute them here only.
        for (m, rect) in members.iter().zip(rects.iter().skip(1)) {
            if m.uid == 0 {
                continue;
            }
            let silenced = g.silenced.contains(&m.uid);
            let pinned = self.seats.pinned.as_ref() == Some(&seats::seat_of(m));
            let tile = ui.interact(
                *rect,
                ui.scope_id().with(("member", m.uid)),
                egui::Sense::click(),
            );
            crate::components::named(&tile, || member_words(m, silenced));
            tile.context_menu(|ui| {
                menu_body(ui, |ui| {
                    let pin = if pinned {
                        t("group_call.unpin")
                    } else {
                        t("group_call.pin")
                    };
                    let icon = if pinned { icons::X } else { icons::PUSH_PIN };
                    if menu::entry(ui, icon, pin).clicked() {
                        self.seats.pinned = (!pinned).then(|| seats::seat_of(m));
                        ui.close();
                    }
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
            });
        }
        let painter = ui.painter().clone();
        let me = model.account();
        for (i, rect) in rects.iter().take(members.len() + 1).enumerate() {
            painter.rect_filled(*rect, radius::CARD, overlay::TILE);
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
            // Room that "Ring again" takes at the top, where the avatar must not go.
            let again = matches!(state, CallMemberState::Failed(_))
                && i > 0
                && members[i - 1]
                    .user
                    .as_ref()
                    .is_some_and(|u| model.can_ring_again(u));
            let mut label = name.clone();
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
                CallMemberState::Failed(why) => label = call_bar::outcome_text(&label, why),
                _ => {}
            }
            // Kept inside the tile: a reason is long.
            let mut job = egui::text::LayoutJob::simple(
                label,
                theme::semibold(text::SMALL),
                overlay::FG,
                (rect.width() - 20.0).max(0.0),
            );
            job.wrap.max_rows = 3;
            let galley = painter.layout_job(job);
            match tex {
                Some(tex) => {
                    let size = tex.size_vec2();
                    let k = (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
                    let r = Rect::from_center_size(rect.center(), size * k);
                    let image = egui::Image::from_texture(tex)
                        .corner_radius(CornerRadius::same(radius::CARD));
                    let image = if i == 0 {
                        image.uv(Self::local_uv(call))
                    } else {
                        image
                    };
                    image.paint_at(ui, r);
                }
                None => {
                    let d = (rect.height() * 0.4).clamp(32.0, 96.0);
                    // A label of several lines pushes the avatar up; a small tile has no room.
                    let top = rect.top()
                        + if again {
                            input_mode::target(ui.ctx(), 28.0) + 10.0
                        } else {
                            0.0
                        };
                    let bottom = rect.bottom() - galley.size().y - 14.0;
                    let room = bottom - top;
                    let half = d.min(room) / 2.0;
                    let y = (rect.center().y - 8.0).max(top + half).min(bottom - half);
                    if d.min(room) >= 24.0 {
                        avatar::Avatar::new(&name, &user).url(url).paint(
                            ui,
                            model,
                            pos2(rect.center().x, y),
                            d.min(room),
                        );
                    }
                }
            }
            let at = rect.left_bottom() + vec2(10.0, -10.0 - galley.size().y);
            painter.galley(at, galley, overlay::FG);
            if speaking {
                painter.rect_stroke(
                    *rect,
                    radius::CARD,
                    egui::Stroke::new(3.0, status::ACCEPT),
                    egui::StrokeKind::Inside,
                );
            }
        }
        // Someone who did not make it can be rung again.
        for (m, rect) in members.iter().zip(rects.iter().skip(1)) {
            let Some(user) = m.user.as_ref().filter(|u| model.can_ring_again(u)) else {
                continue;
            };
            let height = input_mode::target(ui.ctx(), 28.0);
            let at = Rect::from_center_size(
                rect.center_top() + vec2(0.0, height / 2.0 + 6.0),
                vec2((rect.width() - 16.0).min(140.0), height),
            );
            let button = call_bar::filled(t("group_call.ring_again"), overlay::FILL);
            if ui.put(at, button).clicked() {
                action = Some(CallAction::RingAgain(user.clone()));
            }
        }
        if !hidden.is_empty()
            && let Some(rect) = rects.last()
        {
            self.others(ui, *rect, &hidden);
        }
        // The state line on top: the group and how long, in the room beside the buttons.
        let mut job = egui::text::LayoutJob::simple_singleline(
            format!("{} · {}", g.title, call_bar::status_text(call, now)),
            title_font(),
            overlay::FG_DIM,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(line.width().max(0.0));
        let title = painter.layout_job(job);
        let at = line.center() - title.size() / 2.0;
        painter.galley(at, title, overlay::FG_DIM);
        action
    }

    /// The tile of those without one: how many, and on a press their names. Choosing one pins
    /// them, which gives them a tile.
    fn others(&mut self, ui: &mut Ui, rect: Rect, hidden: &[&CallMember]) {
        ui.painter().rect_filled(rect, radius::CARD, overlay::TILE);
        let muted = hidden.iter().filter(|m| m.muted).count();
        let mut words = tf("group_call.others", &[("n", &hidden.len().to_string())]);
        if muted > 0 {
            words = format!("{words}\n{} {muted}", icons::MICROPHONE_SLASH);
        }
        let more = ui.put(rect, call_bar::filled(&words, overlay::TILE));
        egui::Popup::menu(&more).show(|ui| {
            menu_body(ui, |ui| {
                let list = egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for m in hidden {
                            let name = if m.name.is_empty() {
                                t("group_call.member").to_owned()
                            } else {
                                m.name.clone()
                            };
                            let icon = if m.muted {
                                icons::MICROPHONE_SLASH
                            } else {
                                icons::USER
                            };
                            if menu::entry(ui, icon, &name).clicked() {
                                self.seats.pinned = Some(seats::seat_of(m));
                                ui.close();
                            }
                        }
                    });
                finger_scroll(ui, &list);
            });
        });
    }

    /// The view switch's label and whether there is a snapshot button, for a call that has
    /// them.
    fn views(&self, call: &Call) -> Option<(&'static str, bool)> {
        let group = call.group.is_some();
        if call.phase != CallPhase::Connected || (!group && self.remote.handle.is_none()) {
            return None;
        }
        let label = match (group, self.alt_view) {
            (true, false) => t("call.view_speaker"),
            (true, true) => t("call.view_grid"),
            (false, false) => t("call.view_split"),
            (false, true) => t("call.view_full"),
        };
        Some((label, !group))
    }

    /// The view switch and the snapshot button, at the top right of a connected call, from
    /// `top` down. A narrow stage has them in the control row instead. Returns also where they
    /// are.
    fn view_buttons(
        &mut self,
        ui: &mut Ui,
        stage: Rect,
        top: f32,
        call: &Call,
    ) -> (Option<CallAction>, Option<Rect>) {
        let Some((label, snapshot)) = self.views(call).filter(|_| stage.width() >= NARROW) else {
            return (None, None);
        };
        let height = input_mode::target(ui.ctx(), 26.0);
        let rect = Rect::from_min_max(
            pos2(stage.max.x - 300.0, top),
            pos2(stage.max.x - MARGIN, top + height + 2.0),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let grey = overlay::FILL_STRONG;
        let button = |label: &str| filled(label, grey).min_size(vec2(96.0, height));
        if child.add(button(label)).clicked() {
            self.alt_view = !self.alt_view;
        }
        let shot = snapshot && child.add(button(t("call.snapshot"))).clicked();
        (shot.then_some(CallAction::Snapshot), Some(child.min_rect()))
    }

    /// "You are sharing …" at the top of the stage, with a stop button.
    fn sharing_line(&mut self, ui: &mut Ui, stage: Rect) -> Option<CallAction> {
        let what = self.shared.as_ref().map_or_else(
            || t("call.your_screen").to_owned(),
            |s| s.label().to_owned(),
        );
        let height = input_mode::target(ui.ctx(), 26.0);
        let pill = sharing_height(ui.ctx());
        let rect = Rect::from_center_size(
            pos2(stage.center().x, stage.min.y + 8.0 + pill / 2.0),
            vec2(stage.width().min(520.0), pill),
        );
        ui.painter().rect_filled(rect, pill / 2.0, status::CAUTION);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(14.0, 2.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let mut action = None;
        if child
            .add(filled(t("call.stop_sharing"), status::DECLINE).min_size(vec2(96.0, height)))
            .clicked()
        {
            action = Some(CallAction::ShareScreen(None));
        }
        child.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let label = RichText::new(tf("call.sharing", &[("what", &what)]))
                .color(overlay::FG)
                .font(theme::semibold(text::SMALL));
            ui.add(egui::Label::new(label).truncate());
        });
        action
    }

    /// The buttons of the control row for `call`, in the order they show, with their labels,
    /// tips and fills.
    fn buttons(
        &self,
        call: &Call,
        stage_narrow: bool,
    ) -> Vec<(Control, &'static str, Option<&'static str>, Color32)> {
        let grey = overlay::FILL_STRONG;
        let connected = call.phase == CallPhase::Connected;
        let mut out = Vec::new();
        if call.video {
            let camera = if call.camera_on {
                t("call.camera_off")
            } else {
                t("call.camera_on")
            };
            out.push((Control::Camera, camera, Some(t("call.camera_tip")), grey));
        }
        let mute = if call.muted {
            t("call.unmute")
        } else {
            t("call.mute")
        };
        out.push((Control::Mute, mute, Some(t("call.mute_tip")), grey));
        if let Some(platform) = call_controls() {
            if connected {
                // Named for what a press does, as the camera button is.
                let speaker = if (platform.speaker_on)() {
                    t("call.speaker_off")
                } else {
                    t("call.speaker_on")
                };
                out.push((Control::Speaker, speaker, None, grey));
            }
            if call.video && call.camera_on {
                out.push((Control::Flip, t("call.flip_camera"), None, grey));
            }
        }
        if call.group.is_none() && connected {
            let hold = if call.held {
                t("call.resume")
            } else {
                t("call.hold")
            };
            out.push((Control::Hold, hold, None, grey));
        }
        // Android cannot share its screen yet: that needs MediaProjection.
        if call.video && connected && !cfg!(target_os = "android") {
            if call.sharing {
                out.push((Control::Share, t("call.stop_sharing"), None, grey));
            } else {
                let tip = Some(t("call.share_screen_tip"));
                out.push((Control::Share, t("call.share_screen"), tip, grey));
            }
        }
        if call.phase != CallPhase::Ending {
            out.push((Control::Tools, t("calltools.title"), None, grey));
        }
        if self.can_pop_out && call.phase != CallPhase::Ending {
            out.push((
                Control::PopOut,
                t("call.pop_out"),
                Some(t("call.pop_out_tip")),
                grey,
            ));
        }
        if call.group.is_some() && connected {
            out.push((Control::Add, t("group_call.add"), None, grey));
        }
        if call.phase != CallPhase::Ending {
            let leave = if call.group.is_some() {
                t("group_call.leave")
            } else {
                t("call.hang_up")
            };
            out.push((Control::Leave, leave, None, status::DECLINE));
        }
        out.push((
            Control::Chats,
            t("call.chats"),
            Some(t("call.back_tip")),
            grey,
        ));
        let full = if self.fullscreen {
            t("call.exit_full")
        } else {
            t("call.full_screen")
        };
        out.push((Control::Fullscreen, full, None, grey));
        if stage_narrow && let Some((view, snapshot)) = self.views(call) {
            out.push((Control::View, view, None, grey));
            if snapshot {
                out.push((Control::Snapshot, t("call.snapshot"), None, grey));
            }
        }
        out
    }

    fn controls(&mut self, ui: &mut Ui, rect: Rect, call: &Call) -> Option<CallAction> {
        let touch = input_mode::is_touch(ui.ctx());
        let height = input_mode::target(ui.ctx(), 32.0);
        self.can_pop_out = pop_out::available(ui.ctx());
        let narrow = rect.width() - 2.0 * MARGIN < NARROW;
        let margin = if narrow { 8.0 } else { MARGIN };
        let inner = rect.shrink2(vec2(margin, if touch { 8.0 } else { 12.0 }));
        let (min_width, gap) = if narrow { (56.0, 4.0) } else { (96.0, 12.0) };
        let buttons = self.buttons(call, rect.width() < NARROW);
        let ranked: Vec<(u8, f32)> = buttons
            .iter()
            .map(|&(control, label, ..)| {
                if control == Control::Speaker {
                    return (control.rank(), height);
                }
                let text = ui.painter().layout_no_wrap(
                    label.to_owned(),
                    theme::semibold(text::BODY),
                    overlay::FG,
                );
                let width = text.size().x + 2.0 * ui.spacing().button_padding.x;
                (control.rank(), width.max(min_width))
            })
            .collect();
        let kept = inline(&ranked, inner.width(), gap, height);
        let all = kept.iter().all(|k| *k);
        let total = if all && !narrow {
            let widths: f32 = buttons
                .iter()
                .map(|b| {
                    if b.0 == Control::Speaker {
                        height
                    } else {
                        min_width + 8.0
                    }
                })
                .sum();
            #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
            let gaps = (buttons.len() as f32 - 1.0) * gap;
            widths + gaps
        } else {
            let shown = ranked.iter().zip(&kept).filter(|(_, k)| **k);
            let widths: f32 = shown.map(|(b, _)| b.1 + gap).sum();
            if all { widths - gap } else { widths + height }
        };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
        let mut clicked = None;
        for (&(control, label, tip, fill), _) in buttons.iter().zip(&kept).filter(|(_, k)| **k) {
            let size = vec2(min_width, height);
            let mut response = control_button(ui, control, label, fill, size);
            if let Some(tip) = tip {
                response = response.on_hover_text(tip);
            }
            if response.clicked() {
                clicked = Some(control);
            }
        }
        if !all {
            let left = buttons.iter().zip(&kept).filter(|(_, k)| !**k);
            let left: Vec<(Control, &str)> = left.map(|(b, _)| (b.0, b.1)).collect();
            clicked = overflow_menu(ui, &left, height).or(clicked);
        }
        match clicked? {
            Control::Camera => return Some(CallAction::Camera(!call.camera_on)),
            Control::Mute => return Some(CallAction::Mute(!call.muted)),
            c @ (Control::Speaker | Control::Flip) => platform_switch(c),
            Control::Hold => return Some(CallAction::Hold(!call.held)),
            Control::Share if call.sharing => return Some(CallAction::ShareScreen(None)),
            Control::Share => self.picker = Some((self.sources)()),
            Control::Add => return Some(CallAction::OpenAddMembers),
            Control::Tools => return Some(CallAction::OpenTools),
            Control::Leave => return Some(CallAction::HangUp),
            Control::Chats => self.minimized = true,
            Control::PopOut => self.pop_out(call),
            Control::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            Control::View => self.alt_view = !self.alt_view,
            Control::Snapshot => return Some(CallAction::Snapshot),
        }
        None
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
                dialog::body(ui, |ui| {
                    let p = theme::palette(ui);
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
                                .font(theme::semibold(text::BODY))
                                .color(p.text),
                        );
                        for s in items {
                            let share = Button::secondary(s.label()).full_width().one_line();
                            if share.show(ui).clicked() {
                                self.shared = Some(s.clone());
                                action = Some(CallAction::ShareScreen(Some(s.clone())));
                                close = true;
                            }
                        }
                        ui.add_space(space::M);
                    }
                    // Only the macOS capture draws the pointer (xcap's limit).
                    if !cfg!(target_os = "macos") && !sources.is_empty() {
                        ui.label(
                            RichText::new(t("calltools.no_pointer"))
                                .font(egui::FontId::proportional(text::SMALL))
                                .color(p.text_secondary),
                        );
                        ui.add_space(space::M);
                    }
                    ui.label(
                        RichText::new(t("calltools.share_privacy"))
                            .font(egui::FontId::proportional(text::SMALL))
                            .color(p.text_secondary),
                    );
                    ui.add_space(space::M);
                    if Button::secondary(t("common.cancel")).show(ui).clicked() {
                        close = true;
                    }
                });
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
        let rect = mini_rect(screen, width, picture.map(egui::TextureHandle::size_vec2));
        let (pos, size) = (rect.min, rect.size());
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(mini_id(), (pass, rect)));
        egui::Area::new(egui::Id::unique("zalor-video-mini"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                crate::components::named(&response, || t("a11y.full_player").to_owned());
                ui.painter().rect_filled(rect, radius::CARD, overlay::STAGE);
                match picture {
                    Some(tex) => {
                        egui::Image::from_texture(tex)
                            .corner_radius(CornerRadius::same(radius::CARD))
                            .paint_at(ui, rect);
                    }
                    None => {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("{}\n{}", call.peer_name, call_bar::status_text(call, now)),
                            theme::semibold(text::SMALL),
                            overlay::FG,
                        );
                    }
                }
                if call.sharing {
                    ui.painter().rect_stroke(
                        rect,
                        radius::CARD,
                        egui::Stroke::new(3.0, status::DECLINE),
                        egui::StrokeKind::Inside,
                    );
                    let mut words = egui::text::LayoutJob::simple(
                        t("call.lock_sharing_on").to_owned(),
                        theme::semibold(text::SMALL),
                        overlay::FG,
                        rect.width() - 2.0 * space::S,
                    );
                    words.halign = egui::Align::Center;
                    let words = ui.painter().layout_job(words);
                    let at = rect.center_top() + vec2(0.0, space::XS);
                    ui.painter().galley(at, words, overlay::FG);
                }
                if response.on_hover_text(t("call.open_call")).clicked() {
                    self.minimized = false;
                }
            });
    }
}

fn mini_id() -> egui::Id {
    egui::Id::unique("zalor-video-mini-rect")
}

/// Where the minimized call goes in `screen`, `width` wide for a `picture` of that shape. A tall
/// picture (a phone held upright) is made narrower, so that the top of the app stays free.
fn mini_rect(screen: Rect, width: f32, picture: Option<egui::Vec2>) -> Rect {
    let size = picture.map_or(vec2(width, width * 9.0 / 16.0), |s| {
        let size = vec2(width, width * s.y / s.x.max(1.0));
        size * (screen.height() * 0.4 / size.y).min(1.0)
    });
    let pos = pos2(
        screen.max.x - size.x - MARGIN,
        screen.max.y - size.y - MARGIN - 40.0,
    );
    Rect::from_min_size(pos, size)
}

/// Where the minimized call is on screen now, if it is: the video's corner window keeps off it.
#[cfg(not(target_arch = "wasm32"))]
pub fn mini_on_screen(ctx: &egui::Context) -> Option<Rect> {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, Rect)>(mini_id()))
        .filter(|(pass, _)| pass + 1 >= now)
        .map(|(_, rect)| rect)
}

/// Over the peer's picture, which otherwise says nothing of it: the connection is poor.
fn connection_pill(ui: &Ui, bottom: f32, call: &Call) {
    let key = match call.link {
        CallLink::Good => return,
        CallLink::PeerUnstable => "call.peer_unstable",
        CallLink::OwnUnstable => "call.own_unstable",
        CallLink::Reconnecting => "call.reconnecting",
    };
    let painter = ui.painter();
    let galley =
        painter.layout_no_wrap(t(key).to_owned(), theme::semibold(text::SMALL), overlay::FG);
    let size = galley.size() + vec2(2.0 * space::L, space::M);
    let rect = Rect::from_center_size(
        pos2(ui.max_rect().center().x, bottom - size.y / 2.0 - space::M),
        size,
    );
    painter.rect_filled(rect, size.y / 2.0, status::CAUTION);
    painter.galley(rect.center() - galley.size() / 2.0, galley, overlay::FG);
}

/// The room pictures need above a fold for it to be used.
const TABLE_ROOM: f32 = 160.0;

/// Where the pictures of a stage end: above a fold across it (`table`), else at the control row.
fn video_floor(table: Option<(f32, f32)>, stage: Rect, controls_top: f32) -> f32 {
    table
        .map(|(top, _)| top)
        .filter(|top| *top >= stage.min.y + TABLE_ROOM && *top < controls_top)
        .unwrap_or(controls_top)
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
        theme::semibold(text::HEADLINE),
        overlay::FG,
    );
    painter.text(
        center + vec2(0.0, size * 0.5 + 42.0),
        egui::Align2::CENTER_CENTER,
        line,
        crate::theme::regular(text::BODY),
        overlay::FG_DIM,
    );
}

/// A member's tile in words: the name, and what the tile's icons and colour say.
fn member_words(m: &CallMember, silenced: bool) -> String {
    let name = if m.name.is_empty() {
        t("group_call.member").to_owned()
    } else {
        crate::describe::name(&m.name)
    };
    let name = name.as_str();
    let mut words = match m.state {
        CallMemberState::Calling => tf("group_call.member_calling", &[("name", name)]),
        CallMemberState::Ringing => tf("group_call.member_ringing", &[("name", name)]),
        CallMemberState::Failed(why) => call_bar::outcome_text(name, why),
        _ => name.to_owned(),
    };
    for (on, key) in [
        (m.muted, "a11y.mic_off"),
        (m.speaking, "a11y.speaking"),
        (silenced, "a11y.silenced"),
    ] {
        if on {
            words = format!("{words}, {}", t(key));
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_open_on_a_table_the_pictures_stay_above_the_fold() {
        let stage = Rect::from_min_size(pos2(0.0, 0.0), vec2(700.0, 800.0));
        let controls = 800.0 - CONTROLS_HEIGHT;
        assert_eq!(video_floor(Some((390.0, 410.0)), stage, controls), 390.0);
        assert_eq!(video_floor(None, stage, controls), controls);
        // A fold under the buttons or too near the top divides nothing.
        assert_eq!(video_floor(Some((780.0, 790.0)), stage, controls), controls);
        assert_eq!(video_floor(Some((60.0, 70.0)), stage, controls), controls);
    }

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

    #[test]
    fn a_hidden_chats_picture_shows_only_in_a_window_opened_knowing_it() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        ctx.set_embed_viewports(false);
        let texture = ctx.load_texture(
            "peer",
            ColorImage::filled([4, 4], Color32::WHITE),
            TextureOptions::default(),
        );
        let id = texture.id();
        let mut view = VideoView::default();
        view.remote.handle = Some(texture);
        let call = Call {
            call_id: Some(5),
            conv: zalor_model::ConvId::new("a"),
            peer: zalor_model::UserId::new("bob"),
            peer_name: "Bob".into(),
            outgoing: true,
            video: true,
            phase: CallPhase::Connected,
            connected_at: None,
            muted: false,
            peer_muted: false,
            camera_on: true,
            peer_camera_on: true,
            held: false,
            peer_held: false,
            link: CallLink::default(),
            sharing: false,
            group: None,
        };
        let drawn = |draw: &mut dyn FnMut(&mut Ui)| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| draw(ui));
            out.textures_delta.clear();
            out.shapes.iter().any(|s| s.shape.texture_id() == id)
        };
        let now = Timestamp(0);
        for (private, shows) in [(false, true), (true, false)] {
            assert_eq!(
                drawn(&mut |ui| view.show_picture_in_picture(ui, &call, now, private)),
                shows
            );
        }
        // Opened, then the chat is hidden: the picture goes. Opened from the hidden chat's
        // call: it is there.
        for (frames, shows) in [([false, true], false), ([true, true], true)] {
            view.pop_out(&call);
            let mut last = false;
            for hidden in frames {
                last = drawn(&mut |ui| {
                    let ctx = ui.ctx().clone();
                    view.show_pop_out(&ctx, &call, now, hidden);
                });
            }
            assert_eq!(last, shows, "{frames:?}");
        }
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_share_picker_fits() {
        let mut view = VideoView {
            picker: Some(vec![
                ScreenSource::Monitor {
                    id: 1,
                    name: "Màn hình chính".into(),
                },
                ScreenSource::Window {
                    id: 2,
                    title: crate::test_support::LONG.into(),
                },
            ]),
            ..VideoView::default()
        };
        fits_a_finger("zalor-share-picker", |ui| {
            view.picker(ui.ctx());
        });
    }
}
