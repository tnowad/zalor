//! The in-app video player: a full-window overlay like the picture viewer. Clicking a video in
//! the log opens it; the video downloads to a temporary file (a progress bar meanwhile), then
//! plays through a [`zalor_video::VideoPlayer`] with a controls bar: play/pause, the time, a seek
//! bar, volume and full screen. Space, the arrows, M and F work from the keyboard; Escape closes
//! (leaving full screen first). "Open in system player" hands the video to the desktop's app.
//!
//! The player lives on the UI thread ([`VIEWER`]); decoding runs on its own thread and only
//! wakes the UI when a new picture is ready.
//!
//! On a touchscreen the picture fills the window and a tap shows or hides the controls; a double
//! tap on the left or right third seeks, in the middle plays or pauses; a swipe down closes. A
//! narrow window gives the seek bar its own row.

use crate::tokens::overlay;
use crate::tokens::{radius, text};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align2, ColorImage, Context, CornerRadius, Key, Order, Pos2, Rect, Sense, TextureHandle,
    TextureOptions, Vec2, ViewportCommand, pos2, vec2,
};
use zalor_audio::Output;
use zalor_model::media_hub::{self, MediaControl, MediaKind, NowPlaying};
use zalor_model::{Command, ConvId, State, VideoLoad, format_duration};
use zalor_video::{Opening, VideoPlayer};

use crate::i18n::{t, tf};
use crate::image_viewer::{BUTTON, button, id};
use crate::swipe::{self, Direction, Swipe};
use crate::{icons, input_mode, theme};

/// What the overlay asks the app to do.
#[derive(Clone, PartialEq)]
pub enum VideoAction {
    /// Send this command (the download, again).
    Command(Box<Command>),
    /// Download the video and open it with the system's app.
    OpenExternally { url: String, name: String },
}

zalo_redact::redacted_debug!(
    enum VideoAction {
        OpenExternally,
    },
    nested { Command }
);

/// How far the arrow keys seek.
const SKIP_MS: u64 = 5_000;
pub(crate) mod float;
mod mini;

/// How much each volume key press changes the volume.
const VOLUME_STEP: f32 = 0.1;
const BAR_HEIGHT: f32 = 64.0;
/// Below this width the seek bar gets a row of its own.
const TWO_ROWS: f32 = 560.0;

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent states of one player"
)]
struct Session {
    url: String,
    name: String,
    player: Option<VideoPlayer>,
    /// The file's header being read, before the player.
    opening: Option<Opening>,
    /// A call connected since it was opened: it waits for a press of play.
    held: bool,
    /// Why the video cannot play (the player would not open it).
    error: Option<String>,
    texture: Option<TextureHandle>,
    shown_generation: u64,
    fullscreen: bool,
    volume: f32,
    muted: bool,
    speed: f32,
    /// Playing in a corner of the window, over the app, and where it was dragged to.
    mini: bool,
    mini_at: Option<Pos2>,
    /// The conversation it was opened from.
    conv: Option<ConvId>,
    /// Who sent it (the conversation's name), for the desktop's media controls.
    artist: String,
    /// Touch: what the finger's gesture is doing.
    touch: Gesture,
    /// Where the picture was last drawn in the window, for the phone's picture in picture.
    shown_at: Option<Rect>,
    /// The chat's messages had the video: once they no longer do, it goes.
    in_chat: bool,
    /// Where a player that was given up stood, for the next one.
    resume_ms: Option<u64>,
}

/// The state of the touch gestures; all idle with a mouse.
#[derive(Clone, Copy, Debug, Default)]
struct Gesture {
    /// The controls are hidden (a tap brings them back).
    hidden: bool,
    /// A tap waiting to see that it is not the first half of a double tap.
    tap: Option<f64>,
    swipe: Option<Swipe>,
    /// Two fingers touched: the rest of this touch is neither a swipe nor a tap.
    pinched: bool,
}

struct Viewer {
    session: Option<Session>,
    make_output: Rc<dyn Fn() -> Box<dyn Output>>,
}

thread_local! {
    static VIEWER: RefCell<Viewer> = RefCell::new(Viewer {
        session: None,
        make_output: Rc::new(zalor_audio::default_output),
    });
}

/// Makes the players of this thread play through `make` (tests use [`zalor_audio::FakeOutput`]).
#[cfg(test)]
pub(crate) fn use_output(make: impl Fn() -> Box<dyn Output> + 'static) {
    VIEWER.with(|v| v.borrow_mut().make_output = Rc::new(make));
}

/// Whether the video overlay is open over the app (not playing in its corner).
pub(crate) fn is_open() -> bool {
    VIEWER.with(|v| v.borrow().session.as_ref().is_some_and(|s| !s.mini))
}

/// Whether the video open on this thread is one of `conv`: a surface draws only its own.
pub(crate) fn of(conv: &ConvId) -> bool {
    VIEWER.with(|v| {
        let v = v.borrow();
        v.session
            .as_ref()
            .is_some_and(|s| s.conv.as_ref() == Some(conv))
    })
}

/// Whether that video is playing.
#[cfg(any(target_os = "android", test))]
pub(crate) fn sounds(conv: &ConvId) -> bool {
    of(conv)
        && VIEWER.with(|v| {
            let v = v.borrow();
            let player = v.session.as_ref().and_then(|s| s.player.as_ref());
            player.is_some_and(VideoPlayer::is_playing)
        })
}

/// Pauses the video of `conv`, which may no longer be seen or heard.
pub(crate) fn pause_from(conv: &ConvId) {
    if of(conv) {
        pause();
    }
}

/// Gives up the player of the video of `conv`, whose surface is off the screen: its decoder,
/// sound and picture. The file and the place in it are kept, and the next frame makes a new
/// player there, paused.
pub(crate) fn release_from(conv: &ConvId) {
    if !of(conv) {
        return;
    }
    VIEWER.with(|v| {
        let mut v = v.borrow_mut();
        let Some(s) = v.session.as_mut() else {
            return;
        };
        if let Some(player) = s.player.take() {
            s.resume_ms = Some(player.position_ms());
            s.held = true;
        }
        s.opening = None;
        s.texture = None;
        s.shown_generation = 0;
    });
}

/// Whether the messages of `conv` hold the video at `url`; `None` while they are not known.
fn holds(state: &State, conv: &ConvId, url: &str) -> Option<bool> {
    let window = state.messages(conv)?;
    Some(window.iter().any(|m| {
        matches!(&m.body, zalor_model::MessageBody::Attachment(a)
            if a.url.as_deref() == Some(url) || a.full_url.as_deref() == Some(url))
    }))
}

/// Whether the video may not go on: its message was recalled, deleted or ran out of time, or
/// its chat was hidden and is not the one open behind its PIN.
fn gone(state: &State, s: &mut Session) -> bool {
    let Some(conv) = &s.conv else {
        return false;
    };
    if state.is_hidden(conv) && state.active() != Some(conv) {
        return true;
    }
    match holds(state, conv, &s.url) {
        Some(true) => {
            s.in_chat = true;
            false
        }
        // One opened from elsewhere, as from the gallery, was never there to be taken away.
        Some(false) => s.in_chat,
        None => false,
    }
}

/// Closes the video of `conv`: its surface goes.
pub(crate) fn close_from(state: &mut State, conv: &ConvId) -> Option<Command> {
    // With no window of its own there is nothing to tell the context.
    of(conv).then(|| close(&Context::default(), state))?
}

/// Whether the video plays in the corner of the window.
#[cfg(test)]
pub(crate) fn is_mini() -> bool {
    VIEWER.with(|v| v.borrow().session.as_ref().is_some_and(|s| s.mini))
}

/// Runs `f` on the open overlay's player.
#[cfg(test)]
pub(crate) fn with_player<T>(f: impl FnOnce(&mut VideoPlayer) -> T) -> Option<T> {
    VIEWER.with(|v| {
        v.borrow_mut()
            .session
            .as_mut()
            .and_then(|s| s.player.as_mut())
            .map(f)
    })
}

/// Opens the overlay on the video at `url` and returns the command that downloads it (none when
/// it is downloaded already or signed out). Another video that was open is closed first.
pub fn open(ctx: &Context, state: &mut State, url: &str, name: &str) -> Option<Command> {
    let _ = close(ctx, state);
    // Keys belong to the player now, not to a text field behind it.
    if let Some(focus) = ctx.memory(egui::Memory::focused) {
        ctx.memory_mut(|m| m.surrender_focus(focus));
    }
    VIEWER.with(|v| {
        v.borrow_mut().session = Some(Session {
            url: url.to_owned(),
            name: name.to_owned(),
            player: None,
            held: false,
            opening: None,
            error: None,
            texture: None,
            shown_generation: 0,
            fullscreen: false,
            volume: 1.0,
            muted: false,
            speed: 1.0,
            mini: false,
            mini_at: None,
            conv: state.active().cloned(),
            artist: String::new(),
            touch: Gesture::default(),
            shown_at: None,
            in_chat: false,
            resume_ms: None,
        });
    });
    state.request_video(url)
}

/// Names who sent the video that is open, for the media controls of the desktop.
pub fn set_artist(artist: &str) {
    VIEWER.with(|v| {
        if let Some(s) = &mut v.borrow_mut().session {
            artist.clone_into(&mut s.artist);
        }
    });
}

/// The open video as the desktop's media controls see it (`None` before it plays).
pub fn now_playing() -> Option<NowPlaying> {
    VIEWER.with(|v| {
        let v = v.borrow();
        let s = v.session.as_ref()?;
        let p = s.player.as_ref()?;
        Some(NowPlaying {
            kind: MediaKind::Video,
            id: media_hub::id_of(&s.url),
            title: s.name.clone(),
            artist: s.artist.clone(),
            length_ms: p.duration_ms(),
            position_ms: p.position_ms(),
            playing: p.is_playing(),
            can_seek: p.duration_ms() > 0,
        })
    })
}

/// Pauses the open video (a call started).
pub fn pause() {
    VIEWER.with(|v| {
        if let Some(s) = v.borrow_mut().session.as_mut() {
            s.held = true;
            if let Some(p) = &mut s.player {
                p.pause();
            }
        }
    });
}

/// Applies a media key to the open video. Stop closes the overlay.
pub fn control(ctx: &Context, state: &mut State, control: MediaControl) {
    if control == MediaControl::Stop {
        close(ctx, state);
        return;
    }
    VIEWER.with(|v| {
        let mut v = v.borrow_mut();
        let Some(p) = v.session.as_mut().and_then(|s| s.player.as_mut()) else {
            return;
        };
        match control {
            MediaControl::Play => p.play(),
            MediaControl::Pause => p.pause(),
            MediaControl::PlayPause => p.toggle(),
            MediaControl::SeekBy(ms) => {
                p.seek_ms(p.position_ms().saturating_add_signed(ms));
            }
            MediaControl::SeekTo(ms) => p.seek_ms(ms),
            MediaControl::Stop => {}
        }
    });
    ctx.request_repaint();
}

/// Closes the overlay: stops the player and deletes the temporary file. Closing while the video
/// still downloads returns the command that stops the download.
pub fn close(ctx: &Context, state: &mut State) -> Option<Command> {
    let session = VIEWER.with(|v| v.borrow_mut().session.take())?;
    finish(ctx, state, session)
}

fn finish(ctx: &Context, state: &mut State, session: Session) -> Option<Command> {
    let Session {
        url,
        player,
        fullscreen,
        ..
    } = session;
    // The decoder thread has the file open: stop it before deleting.
    drop(player);
    if fullscreen {
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
    }
    // A download still running stops with the overlay; its partial file goes with it.
    if let Some(cancel) = state.cancel_download(&url) {
        return Some(cancel);
    }
    if let Some(path) = state.forget_video(&url) {
        let _ = std::fs::remove_file(path);
    }
    None
}

/// The keys of one frame.
#[derive(Clone, Copy, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per key")]
struct Keys {
    escape: bool,
    fullscreen: bool,
    mute: bool,
    up: bool,
    down: bool,
    toggle: bool,
    mini: bool,
    forward: bool,
    back: bool,
}

/// Where everything of the overlay goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Layout {
    /// The picture is fitted into this.
    pub area: Rect,
    pub bar: Rect,
    pub play: Rect,
    pub time: Pos2,
    pub seek: Rect,
    pub mute: Rect,
    pub volume: Rect,
    pub speed: Rect,
    pub fullscreen: Rect,
}

/// The layout of a window `screen` with a mouse's button sizes.
#[cfg(test)]
pub(crate) fn layout(screen: Rect) -> Layout {
    layout_for(screen, BUTTON, false)
}

/// The layout with buttons `size` wide; with a finger (`touch`) the controls lie over the
/// picture, which gets the whole window.
pub(crate) fn layout_for(screen: Rect, size: f32, touch: bool) -> Layout {
    let two_rows = screen.width() < TWO_ROWS;
    let height = if two_rows {
        2.0 * size + 24.0
    } else {
        BAR_HEIGHT
    };
    let bar = Rect::from_min_max(pos2(screen.min.x, screen.max.y - height), screen.max);
    let (seek_y, mid) = if two_rows {
        (bar.min.y + 8.0 + size / 2.0, bar.max.y - 8.0 - size / 2.0)
    } else {
        (bar.center().y, bar.center().y)
    };
    let square = |x: f32| Rect::from_center_size(pos2(x, mid), Vec2::splat(size));
    // A finger needs a taller track to hold.
    let track = if size > BUTTON { size } else { 24.0 };
    let play = square(bar.min.x + 16.0 + size / 2.0);
    let fullscreen = square(bar.max.x - 16.0 - size / 2.0);
    let (time, mute, volume, speed, seek_end) = if two_rows {
        let mute = square(play.max.x + 8.0 + size / 2.0);
        let volume = Rect::from_center_size(pos2(mute.max.x + 8.0 + 40.0, mid), vec2(80.0, track));
        let time = pos2(bar.min.x + 16.0, seek_y);
        let speed = square(volume.max.x + 8.0 + size / 2.0);
        (time, mute, volume, speed, bar.max.x - 16.0)
    } else {
        let volume =
            Rect::from_center_size(pos2(fullscreen.min.x - 12.0 - 40.0, mid), vec2(80.0, track));
        let mute = square(volume.min.x - 8.0 - size / 2.0);
        let speed = square(mute.min.x - 8.0 - size / 2.0);
        let time = pos2(play.max.x + 12.0, mid);
        (time, mute, volume, speed, speed.min.x - 16.0)
    };
    // The time text is about 90 points wide.
    let seek = Rect::from_min_max(
        pos2(time.x + 100.0, seek_y - track / 2.0),
        pos2(seek_end, seek_y + track / 2.0),
    );
    let area = if touch {
        screen
    } else {
        let margin = if screen.width() < 600.0 || screen.height() < 500.0 {
            0.0
        } else {
            24.0
        };
        Rect::from_min_max(
            pos2(screen.min.x + margin, screen.min.y + 56.0),
            pos2(screen.max.x - margin, bar.min.y - 8.0),
        )
    };
    Layout {
        area,
        bar,
        play,
        time,
        seek,
        mute,
        volume,
        speed,
        fullscreen,
    }
}

/// The speeds the speed button goes through.
const SPEEDS: [f32; 4] = [1.0, 1.5, 2.0, 0.5];

fn next_speed(now: f32) -> f32 {
    let at = SPEEDS.iter().position(|s| (s - now).abs() < 0.01);
    SPEEDS[at.map_or(0, |i| (i + 1) % SPEEDS.len())]
}

/// Puts the video in the corner and gives the window back to the app.
fn minimise(ctx: &Context, s: &mut Session) {
    s.mini = true;
    if s.fullscreen {
        s.fullscreen = false;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
    }
}

/// A finger on the backdrop: taps and the swipe down. Returns whether to close.
fn touch_input(ctx: &Context, s: &mut Session, backdrop: &egui::Response) -> bool {
    let (multi, now, origin, at, down) = ctx.input(|i| {
        (
            i.multi_touch().is_some(),
            i.time,
            i.pointer.press_origin(),
            i.pointer.interact_pos(),
            i.any_touches(),
        )
    });
    // The first finger of a pinch may lift as a click: it is not a tap.
    let pinched = s.touch.pinched || multi;
    s.touch.pinched = pinched;
    if pinched {
        s.touch.swipe = None;
        s.touch.tap = None;
    } else {
        // Not `drag_started`: after a cancelled touch egui still counts the drag as running.
        if s.touch.swipe.is_none()
            && down
            && backdrop.dragged()
            && let Some(start) = origin.or(at)
        {
            s.touch.swipe = Some(Swipe::new(start, now));
            s.touch.tap = None;
        }
        if let Some(swipe) = &mut s.touch.swipe
            && let Some(pos) = at
        {
            swipe.update(pos);
        }
    }
    let cancelled = swipe::cancelled(ctx);
    if cancelled {
        s.touch.swipe = None;
    }
    let mut close = false;
    if !down && (cancelled || !backdrop.is_pointer_button_down_on()) {
        s.touch.pinched = false;
        if let Some(swipe) = s.touch.swipe.take() {
            close = swipe.release(now) == Some(Direction::Down);
        }
    }

    let Some(p) = &mut s.player else {
        return close;
    };
    if pinched {
        return close;
    }
    if backdrop.double_clicked() {
        s.touch.tap = None;
        let rect = backdrop.rect;
        let x = at.map_or(rect.center().x, |pos| pos.x);
        if x < rect.min.x + rect.width() / 3.0 {
            p.seek_ms(p.position_ms().saturating_sub(SKIP_MS));
        } else if x > rect.max.x - rect.width() / 3.0 {
            p.seek_ms(p.position_ms().saturating_add(SKIP_MS));
        } else {
            p.toggle();
        }
    } else if backdrop.clicked() {
        s.touch.tap = Some(now);
    } else if swipe::single_tap_due(ctx, &mut s.touch.tap) {
        s.touch.hidden = !s.touch.hidden;
    }
    close
}

/// `x` along `track` as 0.0..=1.0.
pub(crate) fn fraction_at(track: Rect, x: f32) -> f32 {
    if track.width() <= 0.0 {
        return 0.0;
    }
    ((x - track.min.x) / track.width()).clamp(0.0, 1.0)
}

/// `size` scaled to fill `area` as far as it goes, keeping the ratio (it may be enlarged).
pub(crate) fn fit(size: Vec2, area: Vec2) -> Vec2 {
    if size.x <= 0.0 || size.y <= 0.0 {
        return Vec2::ZERO;
    }
    size * (area.x / size.x).min(area.y / size.y)
}

/// `done / total` as 0.0..=1.0.
#[expect(clippy::cast_precision_loss, reason = "a progress fraction")]
fn ratio(done: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (done as f32 / total as f32).clamp(0.0, 1.0)
    }
}

fn text_size(bytes: u64) -> String {
    crate::locale_fmt::size(bytes)
}

/// Draws the overlay if it is open. Returns what the user asked of the app.
#[expect(
    clippy::too_many_lines,
    reason = "the overlay: backdrop, picture, progress, controls and keys"
)]
pub fn show(ctx: &Context, state: &mut State) -> Option<VideoAction> {
    let (mut session, make_output) = VIEWER.with(|v| {
        let mut v = v.borrow_mut();
        (v.session.take(), v.make_output.clone())
    });
    let mut s = session.take()?;
    let mut action = None;
    let mut closed = false;

    if gone(state, &mut s) {
        return finish(ctx, state, s).map(|c| VideoAction::Command(Box::new(c)));
    }

    // The download finished: read the file's header, then open the player.
    if s.player.is_none()
        && s.error.is_none()
        && let Some(VideoLoad::Ready(path)) = state.video(&s.url)
    {
        let wake = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let opening = s
            .opening
            .get_or_insert_with(|| Opening::start(std::path::Path::new(path), wake.clone()));
        if let Some(clip) = opening.take() {
            s.opening = None;
            match clip.and_then(|c| VideoPlayer::from_clip(c, make_output(), wake)) {
                Ok(mut p) => {
                    p.set_speed(s.speed);
                    if let Some(at) = s.resume_ms.take() {
                        p.seek_ms(at);
                    }
                    if !s.held {
                        p.play();
                    }
                    s.player = Some(p);
                }
                Err(e) => s.error = Some(e.to_string()),
            }
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
    if let Some(p) = &mut s.player {
        p.poll();
    }

    if s.mini {
        upload(ctx, &mut s);
        closed = mini::show(ctx, &mut s);
        if closed {
            if let Some(cancel) = finish(ctx, state, s) {
                action = Some(VideoAction::Command(Box::new(cancel)));
            }
        } else {
            VIEWER.with(|v| v.borrow_mut().session = Some(s));
        }
        return action;
    }

    let screen = ctx.content_rect();
    let touch = input_mode::is_touch(ctx);
    let size = input_mode::target(ctx, BUTTON);
    let lay = layout_for(screen, size, touch);
    upload(ctx, &mut s);

    egui::Area::new(id().with("video-area"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            crate::focus_keys::covers(ui);
            // Not stops for the keyboard: it has the player's keys.
            let sense = if touch {
                Sense::CLICK | Sense::DRAG
            } else {
                Sense::CLICK
            };
            let backdrop = ui.interact(screen, id().with("video-backdrop"), sense);
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, overlay::STAGE);

            // Keys. Read them first: the context is locked while `input` runs, so nothing that
            // sends a viewport command or touches the player may happen inside it.
            let keys = ui.input(|i| Keys {
                escape: i.key_pressed(Key::Escape),
                fullscreen: i.key_pressed(Key::F),
                mute: i.key_pressed(Key::M),
                up: i.key_pressed(Key::ArrowUp),
                down: i.key_pressed(Key::ArrowDown),
                toggle: i.key_pressed(Key::Space) || i.key_pressed(Key::K),
                mini: i.key_pressed(Key::P),
                forward: i.key_pressed(Key::ArrowRight),
                back: i.key_pressed(Key::ArrowLeft),
            });
            // Under a dialog the keys are not the player's; over one they are.
            let keys = if ctx.memory(|m| m.allows_interaction(ui.layer_id())) {
                keys
            } else {
                Keys::default()
            };
            if keys.escape {
                if s.fullscreen {
                    s.fullscreen = false;
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                } else {
                    closed = true;
                }
            }
            if keys.fullscreen {
                s.fullscreen = !s.fullscreen;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(s.fullscreen));
            }
            if keys.mute {
                s.muted = !s.muted;
            }
            if keys.mini && s.player.is_some() {
                minimise(ctx, &mut s);
            }
            if keys.up {
                s.volume = (s.volume + VOLUME_STEP).min(1.0);
                s.muted = false;
            }
            if keys.down {
                s.volume = (s.volume - VOLUME_STEP).max(0.0);
            }
            if let Some(p) = &mut s.player {
                if keys.toggle {
                    p.toggle();
                }
                if keys.forward {
                    p.seek_ms(p.position_ms().saturating_add(SKIP_MS));
                }
                if keys.back {
                    p.seek_ms(p.position_ms().saturating_sub(SKIP_MS));
                }
            }

            if touch {
                closed |= touch_input(ctx, &mut s, &backdrop);
            } else {
                s.touch = Gesture::default();
            }
            // Only a playing video may hide its controls: the other states need their buttons.
            let chrome = s.player.is_none() || !s.touch.hidden;
            let drag = s.touch.swipe.map_or(Vec2::ZERO, |d| d.offset()).y.max(0.0);

            // The picture or what stands in for it.
            let centre = lay.area.center();
            let moved = state.moved().get(&s.url);
            let message = match (&s.player, &s.error, state.video(&s.url)) {
                (None, _, _) if moved.is_some() => Some(t("media.moved").to_owned()),
                (None, Some(e), _) => Some(tf("video.failed", &[("reason", e)])),
                (None, None, Some(VideoLoad::Failed(r))) => {
                    Some(tf("video.failed", &[("reason", r)]))
                }
                _ => None,
            };
            let failed = message.is_some();
            if let Some(texture) = &s.texture {
                let rect = Rect::from_center_size(
                    centre + vec2(0.0, drag),
                    fit(texture.size_vec2(), lay.area.size()),
                );
                s.shown_at = Some(rect);
                egui::Image::new(texture).paint_at(ui, rect);
                // A finger's taps are the backdrop's.
                if !touch {
                    let picture = ui.interact(rect, id().with("video-picture"), Sense::CLICK);
                    if picture.double_clicked() {
                        s.fullscreen = !s.fullscreen;
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(s.fullscreen));
                    } else if picture.clicked()
                        && let Some(p) = &mut s.player
                    {
                        p.toggle();
                    }
                }
            } else if let Some(message) = message {
                ui.painter().text(
                    centre - vec2(0.0, 24.0),
                    Align2::CENTER_CENTER,
                    message,
                    theme::regular(text::SUBTITLE),
                    overlay::FG,
                );
                // Beside where it was, or centred where that would leave a narrow window.
                let left = if screen.width() < 400.0 { 0.0 } else { -96.0 };
                let height = input_mode::target(ctx, 32.0);
                let retry = Rect::from_center_size(centre + vec2(left, 28.0), vec2(160.0, height));
                if let Some(host) = moved {
                    let host = crate::media::shown_host(Some(host), &s.url);
                    let label = tf("media.load_from", &[("host", &host)]);
                    let wide = Rect::from_center_size(retry.center(), vec2(280.0, height));
                    if text_button(ui, wide, &label, "load") {
                        crate::media::allow(ctx, &s.url);
                        s.error = None;
                    }
                } else if text_button(ui, retry, t("video.retry"), "retry")
                    && let Some(c) = state.request_video(&s.url)
                {
                    s.error = None;
                    action = Some(VideoAction::Command(Box::new(c)));
                }
            } else if s.player.is_none() {
                let (text, fraction) = match state.video(&s.url) {
                    Some(VideoLoad::Downloading {
                        done,
                        total: Some(total),
                    }) if *total > 0 => (
                        tf(
                            "video.downloading",
                            &[("done", &text_size(*done)), ("total", &text_size(*total))],
                        ),
                        Some(ratio(*done, *total)),
                    ),
                    Some(VideoLoad::Downloading { done, .. }) => (
                        tf("video.downloading_unknown", &[("done", &text_size(*done))]),
                        None,
                    ),
                    _ => (
                        tf("video.downloading_unknown", &[("done", &text_size(0))]),
                        None,
                    ),
                };
                ui.painter().text(
                    centre - vec2(0.0, 24.0),
                    Align2::CENTER_CENTER,
                    text,
                    theme::regular(text::SUBTITLE),
                    overlay::FG,
                );
                let track = Rect::from_center_size(
                    centre + vec2(0.0, 8.0),
                    vec2(280.0_f32.min(screen.width() - 40.0), 6.0),
                );
                ui.painter().rect_filled(
                    track,
                    CornerRadius::same(radius::HAIR),
                    overlay::FILL_STRONG,
                );
                match fraction {
                    Some(f) => {
                        let fill = Rect::from_min_size(track.min, vec2(track.width() * f, 6.0));
                        ui.painter().rect_filled(
                            fill,
                            CornerRadius::same(radius::HAIR),
                            overlay::FG,
                        );
                    }
                    None => {
                        egui::Spinner::new().color(overlay::FG).paint_at(
                            ui,
                            Rect::from_center_size(centre + vec2(0.0, 40.0), Vec2::splat(24.0)),
                        );
                    }
                }
                // The PC lets the user cancel a download; here it also closes the overlay.
                let height = input_mode::target(ctx, 32.0);
                let cancel = Rect::from_center_size(centre + vec2(0.0, 80.0), vec2(120.0, height));
                if text_button(ui, cancel, t("common.cancel"), "video-cancel") {
                    closed = true;
                }
            }

            // Top bar: the name, open in the system player, close.
            if chrome {
                if touch {
                    ui.painter().rect_filled(
                        Rect::from_min_size(screen.min, vec2(screen.width(), 56.0)),
                        CornerRadius::ZERO,
                        overlay::SHADE,
                    );
                }
                let buttons = 4.0 * (size + 8.0) + 16.0;
                ui.painter()
                    .with_clip_rect(Rect::from_min_max(
                        screen.min,
                        pos2(screen.max.x - buttons, screen.min.y + 56.0),
                    ))
                    .text(
                        screen.min + vec2(20.0, 28.0),
                        Align2::LEFT_CENTER,
                        &s.name,
                        theme::regular(text::BODY),
                        overlay::FG,
                    );
                let mut x = screen.max.x - 16.0 - size;
                let mut next_button = |icon: &str, hint: &str, salt: &str| {
                    let rect =
                        Rect::from_min_size(Pos2::new(x, screen.min.y + 8.0), Vec2::splat(size));
                    x -= size + 8.0;
                    button(ui, rect, icon, hint, salt)
                };
                if next_button(icons::X, t("viewer.close"), "video-close") {
                    closed = true;
                }
                if s.player.is_some()
                    && next_button(icons::CARET_DOWN, t("video.mini"), "video-mini")
                {
                    minimise(ctx, &mut s);
                }
                if !crate::host::on_surface(ctx)
                    && float::offered(state, &s)
                    && next_button(icons::PICTURE_IN_PICTURE, t("video.pip"), "video-pip")
                {
                    float::enter();
                }
                // Block sharing: no hand-over to another program, which could save it.
                if !state.active().is_some_and(|c| state.sharing_blocked(c))
                    && next_button(
                        icons::ARROW_SQUARE_OUT,
                        t("video.open_system"),
                        "video-external",
                    )
                {
                    action = Some(VideoAction::OpenExternally {
                        url: s.url.clone(),
                        name: s.name.clone(),
                    });
                }
            }

            // The controls.
            if let Some(p) = &mut s.player {
                p.set_volume(if s.muted { 0.0 } else { s.volume });
            }
            if let Some(p) = &mut s.player
                && chrome
            {
                ui.painter()
                    .rect_filled(lay.bar, CornerRadius::ZERO, overlay::SHADE_STRONG);
                let playing = p.is_playing();
                let (icon, hint) = if playing {
                    (icons::PAUSE, t("video.pause"))
                } else {
                    (icons::PLAY, t("video.play"))
                };
                if button(ui, lay.play, icon, hint, "video-play") {
                    p.toggle();
                }
                let total = p.duration_ms();
                let shown = p.position_ms().min(total);
                ui.painter().text(
                    lay.time,
                    Align2::LEFT_CENTER,
                    format!(
                        "{} / {}",
                        format_duration(u32::try_from(shown / 1000).unwrap_or(0)),
                        format_duration(u32::try_from(total / 1000).unwrap_or(0))
                    ),
                    theme::regular(text::SMALL),
                    overlay::FG,
                );
                // The seek bar.
                let seek = ui
                    .interact(lay.seek, id().with("video-seek"), Sense::click_and_drag())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(t("video.seek"));
                seek.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Slider, true, t("video.seek"))
                });
                if let Some(pos) = seek.interact_pointer_pos()
                    && (seek.clicked() || seek.dragged() || seek.drag_started())
                {
                    p.seek_fraction(fraction_at(lay.seek, pos.x));
                }
                let progress = if total == 0 { 0.0 } else { ratio(shown, total) };
                let track = Rect::from_center_size(lay.seek.center(), vec2(lay.seek.width(), 4.0));
                ui.painter().rect_filled(
                    track,
                    CornerRadius::same(radius::HAIR),
                    overlay::FILL_HOVER,
                );
                let fill = Rect::from_min_size(track.min, vec2(track.width() * progress, 4.0));
                ui.painter()
                    .rect_filled(fill, CornerRadius::same(radius::HAIR), overlay::FG);
                ui.painter().circle_filled(
                    pos2(fill.max.x, track.center().y),
                    if seek.hovered() || seek.dragged() {
                        7.0
                    } else {
                        5.0
                    },
                    overlay::FG,
                );
                let label = format!("{}×", p.speed());
                if button(ui, lay.speed, &label, t("video.speed"), "video-speed") {
                    s.speed = next_speed(p.speed());
                    p.set_speed(s.speed);
                }
                // Volume.
                let (icon, hint) = if s.muted || s.volume <= 0.0 {
                    (icons::SPEAKER_X, t("video.unmute"))
                } else {
                    (icons::SPEAKER_HIGH, t("video.mute"))
                };
                if button(ui, lay.mute, icon, hint, "video-mute") {
                    s.muted = !s.muted;
                    if !s.muted && s.volume <= 0.0 {
                        s.volume = 0.5;
                    }
                }
                let vol = ui
                    .interact(
                        lay.volume,
                        id().with("video-volume"),
                        Sense::click_and_drag(),
                    )
                    .on_hover_text(t("video.volume"));
                vol.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Slider, true, t("video.volume"))
                });
                if let Some(pos) = vol.interact_pointer_pos()
                    && (vol.clicked() || vol.dragged() || vol.drag_started())
                {
                    s.volume = fraction_at(lay.volume, pos.x);
                    s.muted = false;
                }
                let level = if s.muted { 0.0 } else { s.volume };
                let track =
                    Rect::from_center_size(lay.volume.center(), vec2(lay.volume.width(), 4.0));
                ui.painter().rect_filled(
                    track,
                    CornerRadius::same(radius::HAIR),
                    overlay::FILL_HOVER,
                );
                let fill = Rect::from_min_size(track.min, vec2(track.width() * level, 4.0));
                ui.painter()
                    .rect_filled(fill, CornerRadius::same(radius::HAIR), overlay::FG);
                ui.painter()
                    .circle_filled(pos2(fill.max.x, track.center().y), 5.0, overlay::FG);
                p.set_volume(level);
                // Full screen.
                let (icon, hint) = if s.fullscreen {
                    (icons::ARROWS_IN_SIMPLE, t("video.exit_fullscreen"))
                } else {
                    (icons::ARROWS_OUT_SIMPLE, t("video.fullscreen"))
                };
                if button(ui, lay.fullscreen, icon, hint, "video-fullscreen") {
                    s.fullscreen = !s.fullscreen;
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(s.fullscreen));
                }
                if !p.info().has_audio {
                    ui.painter().text(
                        pos2(lay.bar.center().x, lay.bar.min.y - 14.0),
                        Align2::CENTER_CENTER,
                        t("video.no_sound"),
                        theme::regular(text::CAPTION),
                        overlay::FG_DIM,
                    );
                }
            } else if failed {
                // The retry button above carries the page; nothing more to draw.
            }
        });

    if closed {
        if let Some(cancel) = finish(ctx, state, s) {
            action = Some(VideoAction::Command(Box::new(cancel)));
        }
    } else {
        VIEWER.with(|v| v.borrow_mut().session = Some(s));
    }
    action
}

/// Uploads the newest picture, and asks for the next frame while the video plays.
fn upload(ctx: &Context, s: &mut Session) {
    if let Some(p) = &s.player
        && p.generation() != s.shown_generation
        && let Some(frame) = p.frame()
    {
        s.shown_generation = frame.generation;
        let image = ColorImage::from_rgba_unmultiplied(
            [frame.width as usize, frame.height as usize],
            &frame.rgba,
        );
        match &mut s.texture {
            Some(h) if h.size() == image.size => h.set(image, TextureOptions::LINEAR),
            _ => {
                let loaded =
                    crate::texture::load(ctx, "video-frame", image, TextureOptions::LINEAR);
                s.texture = loaded;
            }
        }
    }
    if let Some(p) = &s.player
        && p.is_playing()
    {
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

/// A text button on the dark backdrop. `true` when clicked.
fn text_button(ui: &egui::Ui, rect: Rect, label: &str, salt: &str) -> bool {
    let response = ui
        .interact(rect, id().with(salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::components::named(&response, || label.to_owned());
    let fill = if response.hovered() {
        overlay::FILL_HOVER
    } else {
        overlay::FILL
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius::CARD), fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        theme::regular(text::BODY),
        overlay::FG,
    );
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_fits_the_window_and_keeps_controls_apart() {
        for size in [vec2(1280.0, 800.0), vec2(640.0, 480.0)] {
            let screen = Rect::from_min_size(Pos2::ZERO, size);
            let l = layout(screen);
            assert!(screen.contains_rect(l.bar) && l.area.min.y > 40.0);
            assert!(l.area.max.y <= l.bar.min.y);
            // Left to right: play, time, seek, mute, volume, full screen; none overlap.
            assert!(l.play.max.x < l.time.x);
            assert!(l.time.x + 90.0 <= l.seek.min.x);
            assert!(l.seek.max.x < l.speed.min.x);
            assert!(l.speed.max.x < l.mute.min.x);
            assert!(l.mute.max.x <= l.volume.min.x);
            assert!(l.volume.max.x < l.fullscreen.min.x);
            assert!(l.seek.width() > 100.0, "{}", l.seek.width());
        }
    }

    #[test]
    fn a_click_along_the_seek_bar_is_a_fraction() {
        let track = Rect::from_min_max(pos2(100.0, 0.0), pos2(300.0, 20.0));
        assert!(fraction_at(track, 100.0).abs() < 1e-6);
        assert!((fraction_at(track, 200.0) - 0.5).abs() < 1e-6);
        assert!((fraction_at(track, 300.0) - 1.0).abs() < 1e-6);
        assert!(fraction_at(track, 50.0).abs() < 1e-6);
        assert!((fraction_at(track, 999.0) - 1.0).abs() < 1e-6);
        assert!(fraction_at(Rect::from_min_size(Pos2::ZERO, Vec2::ZERO), 5.0).abs() < 1e-6);
    }

    #[test]
    fn video_fits_the_area_and_may_grow() {
        assert_eq!(
            fit(vec2(64.0, 48.0), vec2(640.0, 640.0)),
            vec2(640.0, 480.0)
        );
        assert_eq!(
            fit(vec2(1920.0, 1080.0), vec2(960.0, 960.0)),
            vec2(960.0, 540.0)
        );
        assert_eq!(fit(Vec2::ZERO, vec2(10.0, 10.0)), Vec2::ZERO);
    }
}
