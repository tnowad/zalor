//! The UI's half of the desktop media integration (`zalor_model::media_hub`).
//!
//! Once per frame, [`MediaSession::frame`]
//!
//! 1. pauses the voice message and the video that play when a call connects (setting "Pause
//!    media during calls"; other players are paused by the call task, `apps/zalor/src/media/mpris.rs`),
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
//! While the app is locked nothing is named to the desktop, and no key turns something on: no
//! unmute, no play, no seek. Mute, pause, stop and hanging up still work.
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
        locked: bool,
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
            if !connected && !locked && crate::diagnostics::device_check::take_control(&control) {
            } else if connected {
                commands.extend(call_control(state, control, locked));
            } else if locked && !matches!(control, MediaControl::Pause | MediaControl::Stop) {
                // Nothing starts to sound behind the lock.
            } else if !video_control(ctx, state, control) {
                crate::voice::with_deck(ctx, |d| d.control(control));
            }
        }
        let now = now_playing(ctx, state, locked);
        #[cfg(any(target_os = "android", test))]
        let now = check_clip(connected, locked).or(now);
        // Offered first: who is told of the change looks at what is offered.
        #[cfg(any(target_os = "android", test))]
        offer_voice(ctx, state, locked);
        hub.publish(now);
        commands
    }
}

#[cfg(any(target_os = "android", test))]
fn offer_voice(ctx: &Context, state: &State, locked: bool) {
    if let Some((audio, id)) = crate::diagnostics::device_check::background_clip() {
        crate::voice_remote::offer(Some(crate::voice_remote::Offered {
            audio,
            id,
            locked,
            check: true,
            account: zalor_model::UserId::new(""),
            conv: zalor_model::ConvId::new(""),
            message: None,
            url: String::new(),
            has_next: false,
            in_sequence: false,
        }));
        return;
    }
    let now = crate::voice::with_deck(ctx, |d| {
        let id = d.now_playing()?.id;
        let audio = d.remote()?;
        let (url, origin) = d.playing_from()?;
        let conv = origin.or_else(|| state.active())?;
        let message = state.messages(conv)?.iter().find_map(|m| match &m.body {
            zalor_model::MessageBody::Attachment(a) if a.url.as_deref() == Some(url) => {
                Some(m.server_id.clone())
            }
            _ => None,
        })?;
        let mut offered = crate::voice_remote::Offered {
            audio,
            id,
            locked,
            check: false,
            account: state.account()?.user_id.clone(),
            conv: conv.clone(),
            message,
            url: url.to_owned(),
            has_next: false,
            in_sequence: crate::chat_prefs::get(ctx).play_voices_in_sequence,
        };
        let now_ms = crate::time_fmt::now().0;
        offered.has_next = offered.next(state, now_ms, false).is_some();
        Some(offered)
    });
    crate::voice_remote::offer(now);
}

/// The device check's clip, shown to the system as a voice message.
#[cfg(any(target_os = "android", test))]
fn check_clip(connected: bool, locked: bool) -> Option<NowPlaying> {
    let (audio, id) =
        crate::diagnostics::device_check::background_clip().filter(|_| !connected && !locked)?;
    Some(NowPlaying {
        kind: MediaKind::Voice,
        id,
        title: crate::voice_title(),
        artist: String::new(),
        length_ms: audio.duration_ms(),
        position_ms: audio.position_ms(),
        playing: audio.is_playing(),
        can_seek: true,
    })
}

/// A media key during a call.
fn call_control(state: &mut State, control: MediaControl, locked: bool) -> Option<Command> {
    let muted = state.call()?.muted;
    match control {
        MediaControl::Play if locked => None,
        MediaControl::PlayPause if locked && muted => None,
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
fn now_playing(ctx: &Context, state: &State, locked: bool) -> Option<NowPlaying> {
    if let Some(call) = state.call().filter(|c| c.phase == CallPhase::Connected) {
        // The desktop shows this outside the app (and on the lock screen): a hidden chat or a
        // locked app gives no name.
        let who = if locked || state.is_hidden(&call.conv) {
            "Zalo"
        } else {
            call.group
                .as_ref()
                .map_or(call.peer_name.as_str(), |g| g.title.as_str())
        };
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
    let video = crate::video_viewer::now_playing();
    #[cfg(target_arch = "wasm32")]
    let video = None;
    let mut playing = video.or_else(|| crate::voice::with_deck(ctx, |d| d.now_playing()))?;
    if locked {
        playing.artist.clear();
    }
    Some(playing)
}

#[cfg(test)]
mod privacy_tests {
    use zalor_model::{ClientEvent, ConvId, ListEvent, Timestamp, UserId};

    use super::*;

    #[test]
    fn a_hidden_chats_call_is_not_named_to_the_desktop() {
        let ctx = Context::default();
        let mut state = State::new();
        let conv = ConvId::new("u:2");
        state.apply(ClientEvent::LoggedIn(zalor_model::Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        state.apply(ClientEvent::CallIncoming {
            call_id: 9,
            conv: conv.clone(),
            peer: UserId::new("2"),
            peer_name: "Lan".into(),
            video: false,
        });
        state.apply(ClientEvent::CallPhase {
            call_id: 9,
            phase: CallPhase::Connected,
            at: Timestamp(1),
        });
        let title = |state: &State| now_playing(&ctx, state, false).map(|n| n.title).unwrap();
        assert!(title(&state).contains("Lan"));
        // A locked app names nobody, and its media keys cannot open the microphone.
        let locked = now_playing(&ctx, &state, true).map(|n| n.title).unwrap();
        assert!(!locked.contains("Lan"), "{locked}");
        assert!(call_control(&mut state, MediaControl::PlayPause, true).is_some());
        assert!(state.call().is_some_and(|c| c.muted));
        for unmute in [MediaControl::Play, MediaControl::PlayPause] {
            assert!(call_control(&mut state, unmute, true).is_none());
        }
        assert!(state.call().is_some_and(|c| c.muted));
        state.apply(ClientEvent::List(ListEvent::HiddenSet(vec![conv])));
        assert!(!title(&state).contains("Lan"));
    }
}
