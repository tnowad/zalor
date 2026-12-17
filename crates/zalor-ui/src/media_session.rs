//! The UI's half of the desktop media integration (`zalor_model::media_hub`).
//!
//! Once per frame, [`MediaSession::frame`]
//!
//! 1. pauses the voice message and the video that play when a call connects (setting "Pause
//!    media during calls"; other players are paused by the call task, `apps/zalor/src/mpris.rs`),
//! 2. applies the media keys that arrived (play, pause, stop, seek) to what is on, and
//! 3. publishes what is on, for MPRIS to show.
//!
//! What a key does depends on what is on, by priority:
//!
//! | On | Play | Pause | Play/Pause | Stop | Seek |
//! |---|---|---|---|---|---|
//! | A connected call | unmute | mute | toggle mute | hang up | no |
//! | The video player | play | pause | toggle | close the player | yes |
//! | A voice message | play | pause | toggle | stop, back to the start | yes |
//!
//! A call wins over a video or voice message while it is connected: a headset button during a
//! call is a mute button, never a hang-up (Stop is the only key that hangs up, and few keyboards
//! have one).

use egui::Context;
use zalor_model::media_hub::{self, MediaControl, MediaKind, NowPlaying};
use zalor_model::{CallPhase, Command, State};

use crate::i18n::{t, tf};

/// What the UI remembers between frames.
#[derive(Default)]
pub(crate) struct MediaSession {
    /// A call was connected on the previous frame.
    call_was_connected: bool,
    /// The hub wakes this window for incoming keys.
    wired: bool,
}

impl MediaSession {
    /// One frame; returns the commands the media keys asked for (mute, hang up).
    pub(crate) fn frame(
        &mut self,
        ctx: &Context,
        state: &mut State,
        pause_in_calls: bool,
    ) -> Vec<Command> {
        let hub = media_hub::hub();
        if !self.wired {
            self.wired = true;
            let ctx = ctx.clone();
            hub.set_control_waker(move || ctx.request_repaint());
        }
        hub.set_pause_in_calls(pause_in_calls);
        let connected = state
            .call()
            .is_some_and(|c| c.phase == CallPhase::Connected);
        if connected && !self.call_was_connected && pause_in_calls {
            crate::voice::with_deck(ctx, crate::voice::Deck::pause);
            #[cfg(not(target_arch = "wasm32"))]
            crate::video_viewer::pause();
        }
        self.call_was_connected = connected;

        let mut commands = Vec::new();
        for control in hub.take_controls() {
            if connected {
                commands.extend(call_control(state, control));
            } else if !video_control(ctx, state, control) {
                crate::voice::with_deck(ctx, |d| d.control(control));
            }
        }
        hub.publish(now_playing(ctx, state));
        commands
    }
}

/// A media key during a call.
fn call_control(state: &mut State, control: MediaControl) -> Option<Command> {
    let muted = state.call()?.muted;
    match control {
        MediaControl::Play => state.set_call_muted(false),
        MediaControl::Pause => state.set_call_muted(true),
        MediaControl::PlayPause => state.set_call_muted(!muted),
        MediaControl::Stop => state.hang_up(),
        MediaControl::SeekBy(_) | MediaControl::SeekTo(_) => None,
    }
}

/// A media key for the video player, if one is open. Returns whether it took the key.
#[cfg(not(target_arch = "wasm32"))]
fn video_control(ctx: &Context, state: &mut State, control: MediaControl) -> bool {
    if crate::video_viewer::now_playing().is_none() {
        return false;
    }
    crate::video_viewer::control(ctx, state, control);
    true
}

#[cfg(target_arch = "wasm32")]
fn video_control(_: &Context, _: &mut State, _: MediaControl) -> bool {
    false
}

/// What is on right now, by priority (see the module doc).
fn now_playing(ctx: &Context, state: &State) -> Option<NowPlaying> {
    if let Some(call) = state
        .call()
        .filter(|c| c.phase == CallPhase::Connected)
    {
        let who = call
            .group
            .as_ref()
            .map_or(call.peer_name.as_str(), |g| g.title.as_str());
        return Some(NowPlaying {
            kind: MediaKind::Call,
            id: call.call_id.map_or(1, u64::from),
            title: tf("call.media_title", &[("name", who)]),
            artist: t("call.media_artist").to_owned(),
            length_ms: 0,
            position_ms: 0,
            playing: !call.muted,
            can_seek: false,
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(video) = crate::video_viewer::now_playing() {
        return Some(video);
    }
    crate::voice::with_deck(ctx, |d| d.now_playing())
}
