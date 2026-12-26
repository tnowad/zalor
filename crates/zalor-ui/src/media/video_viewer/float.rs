//! The video player in a phone's own picture in picture, over other apps. Here is what may float
//! and what the small window draws; the window, its buttons and the sound's audio focus are the
//! phone's ([`VideoHost`], `VideoFloat.java` and `Pip.java`).
//!
//! A video floats only while the app is unlocked, no call runs, and its message is still in a
//! chat that may be shown: not hidden, not recalled or deleted, not disappearing. A video whose
//! message is not loaded does not float. The small window of a call never becomes a video's.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use egui::{Context, CornerRadius, Rect, Ui};
use zalor_audio::Feed;
use zalor_model::{MessageBody, State};

use super::{SKIP_MS, Session, VIEWER, finish, fit, upload};
use crate::tokens::overlay;

/// A video that may float.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Float {
    pub width: u32,
    pub height: u32,
    pub playing: bool,
    /// Where the picture is in the window, in pixels: left, top, right, bottom; all 0 when
    /// not known.
    pub source: [i32; 4],
}

/// What the phone is told of the video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoShown {
    /// It plays with sound, which needs the audio focus.
    pub sounding: bool,
    pub float: Option<Float>,
}

/// A button of the small window, or what the phone asks of the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoButton {
    PlayPause,
    Back,
    Forward,
    /// Another app's sound, headphones pulled out, the app out of sight.
    Pause,
}

impl VideoButton {
    /// The numbers `VideoFloat.java` gives them.
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::PlayPause,
            1 => Self::Back,
            2 => Self::Forward,
            3 => Self::Pause,
            _ => return None,
        })
    }
}

/// The phone's side.
pub trait VideoHost: Send + Sync {
    /// Called when what it is told changes.
    fn show(&self, video: &VideoShown);
    /// Puts the video in the small window now.
    fn enter(&self);
    /// "Keep video playing when I leave".
    fn keeps(&self) -> bool;
    fn set_keeps(&self, on: bool);
}

static HOST: OnceLock<Box<dyn VideoHost>> = OnceLock::new();
static ASKED: Mutex<Vec<VideoButton>> = Mutex::new(Vec::new());
/// The sound of the video that is on, to stop it with no frame drawn.
static SOUND: Mutex<Option<Arc<Feed>>> = Mutex::new(None);

#[derive(Default)]
struct Seen {
    told: VideoShown,
    /// The small window that is open was a call's: no video is drawn into it.
    call_window: bool,
}

thread_local! {
    static SEEN: RefCell<Seen> = RefCell::default();
    #[cfg(test)]
    static TEST_HOST: RefCell<Option<std::rc::Rc<dyn VideoHost>>> = const { RefCell::new(None) };
}

fn host<R>(f: impl FnOnce(&dyn VideoHost) -> R) -> Option<R> {
    #[cfg(test)]
    if let Some(host) = TEST_HOST.with(|h| h.borrow().clone()) {
        return Some(f(host.as_ref()));
    }
    HOST.get().map(|host| f(host.as_ref()))
}

/// Once, by the platform.
pub fn install_video_host(host: Box<dyn VideoHost>) {
    let _ = HOST.set(host);
}

/// From any thread.
pub fn video_button(button: VideoButton) {
    ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(button);
    crate::platform::wake();
}

/// The window went out of sight: the sound stops at once, the player with the next frame.
pub fn video_hidden() {
    if let Some(feed) = SOUND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        feed.hush();
    }
    video_button(VideoButton::Pause);
}

/// The account has the app locked, or a lock is due.
fn locked_now() -> bool {
    crate::app_lock_ui::is_locked()
}

/// Whether the video `url`, opened from the session's chat, may be shown over other apps.
fn may_float(state: &State, s: &Session, locked: bool) -> bool {
    if locked || state.call().is_some() || state.account().is_none() || !state.hidden_known() {
        return false;
    }
    let Some(conv) = s.conv.as_ref().filter(|c| !state.is_hidden(c)) else {
        return false;
    };
    let Some(window) = state.messages(conv) else {
        return false;
    };
    let mut held = false;
    for m in window.iter() {
        if let MessageBody::Attachment(a) = &m.body
            && (a.url.as_deref() == Some(&s.url) || a.full_url.as_deref() == Some(&s.url))
        {
            if state.message_ttl(m) != 0 {
                return false;
            }
            held = true;
        }
    }
    held
}

/// Whether the player offers its picture-in-picture button.
pub(super) fn offered(state: &State, s: &Session) -> bool {
    s.player.is_some() && host(|_| ()).is_some() && may_float(state, s, locked_now())
}

/// The player's picture-in-picture button.
pub(super) fn enter() {
    host(|h| h.enter());
}

/// What the phone is to be told of `s` now.
fn shown(ctx: &Context, state: &State, s: &Session, locked: bool) -> VideoShown {
    let Some(p) = &s.player else {
        return VideoShown::default();
    };
    let playing = p.is_playing() && !p.ended();
    let size = s.texture.as_ref().map(egui::TextureHandle::size);
    let float = size
        .filter(|_| may_float(state, s, locked))
        .and_then(|[width, height]| {
            #[expect(clippy::cast_possible_truncation, reason = "pixels of a window")]
            let px = |v: f32| (v * ctx.pixels_per_point()).round() as i32;
            Some(Float {
                width: u32::try_from(width).ok()?,
                height: u32::try_from(height).ok()?,
                playing,
                source: s.shown_at.map_or([0; 4], |r| {
                    [px(r.min.x), px(r.min.y), px(r.max.x), px(r.max.y)]
                }),
            })
        });
    VideoShown {
        sounding: playing && p.info().has_audio && !locked && state.call().is_none(),
        float,
    }
}

fn tell(video: VideoShown) {
    let changed = SEEN.with(|seen| {
        let mut seen = seen.borrow_mut();
        std::mem::replace(&mut seen.told, video) != video
    });
    if changed {
        host(|h| h.show(&video));
    }
}

/// Tells the phone what the player is now. After the player was drawn.
pub(crate) fn publish(ctx: &Context, state: &State, locked: bool) {
    // The phone's small window and its sound are the app window's: a bubble's video neither
    // floats nor takes their place.
    if host(|_| ()).is_none() || crate::host::on_surface(ctx) {
        return;
    }
    let locked = locked || locked_now();
    let (video, sound) = VIEWER.with(|v| {
        let v = v.borrow();
        v.session.as_ref().map_or_else(Default::default, |s| {
            let sound = s.player.as_ref().and_then(zalor_video::VideoPlayer::sound);
            (shown(ctx, state, s, locked), sound)
        })
    });
    *SOUND.lock().unwrap_or_else(PoisonError::into_inner) = sound;
    tell(video);
}

/// Nothing floats and nothing sounds: the lock engaged.
pub(crate) fn withdraw() {
    if host(|_| ()).is_some() {
        tell(VideoShown::default());
    }
}

/// Before a frame is drawn: what the phone asked for, then what it is to be told. `floating`:
/// the window is the small one. Returns what closing the player asks of the backend.
pub(crate) fn frame(
    ctx: &Context,
    state: &mut State,
    locked: bool,
    floating: bool,
) -> Option<zalor_model::Command> {
    // Before the queue is emptied: without a phone it is not this thread's.
    host(|_| ())?;
    let asked = std::mem::take(&mut *ASKED.lock().unwrap_or_else(PoisonError::into_inner));
    let locked = locked || locked_now();
    let (was_floatable, call_window) = SEEN.with(|seen| {
        let mut seen = seen.borrow_mut();
        seen.call_window = floating && (seen.call_window || state.call().is_some());
        (seen.told.float.is_some(), seen.call_window)
    });
    let mut command = None;
    let session = VIEWER.with(|v| v.borrow_mut().session.take());
    if let Some(mut s) = session {
        for button in asked {
            if let Some(p) = &mut s.player {
                match button {
                    VideoButton::Pause => p.pause(),
                    _ if locked || state.call().is_some() => {}
                    VideoButton::PlayPause => p.toggle(),
                    VideoButton::Back => p.seek_ms(p.position_ms().saturating_sub(SKIP_MS)),
                    VideoButton::Forward => p.seek_ms(p.position_ms().saturating_add(SKIP_MS)),
                }
            }
        }
        // Recalled, deleted or hidden while it floated: it is not there to go back to. A lock
        // or a call only pauses it.
        let gone = floating
            && !call_window
            && was_floatable
            && !locked
            && state.call().is_none()
            && !may_float(state, &s, false);
        if gone {
            command = finish(ctx, state, s);
        } else {
            VIEWER.with(|v| v.borrow_mut().session = Some(s));
        }
    }
    publish(ctx, state, locked);
    command
}

/// The small window: the picture and nothing else, or nothing at all.
pub(crate) fn draw_floating(ui: &mut Ui, state: &State) {
    let area = ui.ctx().content_rect();
    ui.painter()
        .rect_filled(ui.max_rect(), CornerRadius::ZERO, overlay::STAGE);
    let call_window = SEEN.with(|seen| seen.borrow().call_window);
    let session = VIEWER.with(|v| v.borrow_mut().session.take());
    let Some(mut s) = session else {
        return;
    };
    if let Some(p) = &mut s.player {
        p.poll();
    }
    upload(ui.ctx(), &mut s);
    if !call_window
        && may_float(state, &s, locked_now())
        && let Some(texture) = &s.texture
    {
        let rect = Rect::from_center_size(area.center(), fit(texture.size_vec2(), area.size()));
        egui::Image::new(texture).paint_at(ui, rect);
    }
    VIEWER.with(|v| v.borrow_mut().session = Some(s));
}

/// "Keep video playing when I leave", where there is a phone.
pub(crate) fn settings_row(ui: &mut Ui) {
    let Some(was) = host(|h| h.keeps()) else {
        return;
    };
    let mut on = was;
    crate::components::switch::setting(
        ui,
        &mut on,
        crate::i18n::t("settings.keep_video_playing"),
        Some(crate::i18n::t("settings.keep_video_playing_hint")),
        true,
    );
    if on != was {
        host(|h| h.set_keeps(on));
    }
}

#[cfg(test)]
pub(crate) mod test_host {
    use super::*;

    pub(crate) fn use_host(host: std::rc::Rc<dyn VideoHost>) {
        TEST_HOST.with(|h| *h.borrow_mut() = Some(host));
    }
}
