//! The running call's own switches: who is played how loud, push to talk, the "you are muted"
//! warning, who speaks in a 1-1 call, group tile sizes and a paused screen share. Nothing here
//! is signalled to anyone.

use std::collections::HashMap;
use std::time::Duration;

use zalo_call::group_media::pcm_level;
use zalo_call_media::loudness::{SpeechWatch, gain};
use zalo_call_media::{FRAME_SAMPLES, Frame};

use super::{AudioIo, CallDriver, CallUpdate, ClientEvent, Instant};

/// How long one "the talk key is held" lasts. The window says it again while it is held; if it
/// stops (closed, in the background, gone), the microphone is muted again by itself.
const TALK_LEASE: Duration = Duration::from_millis(500);

/// What the user chose for the running call.
#[derive(Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub(super) struct Desk {
    pub(super) deafened: bool,
    /// Percent by media UID (0: the 1-1 peer), where not 100.
    volumes: HashMap<u32, u16>,
    /// The talk key is held: our voice goes out although muted.
    pub(super) talking: bool,
    talking_until: Option<Instant>,
    pub(super) share_paused: bool,
    /// The speaker went away: nothing plays until the user says so.
    pub(super) output_lost: bool,
    /// The system moved the sound and it is not yet known where to.
    pub(super) output_moving: bool,
    /// Listens to the muted microphone.
    muted_speech: SpeechWatch,
    /// Listens to the 1-1 peer.
    peer_speech: SpeechWatch,
}

impl Desk {
    /// Plays `uid`'s frame as loud as chosen.
    pub(super) fn apply(&self, uid: u32, frame: &mut Frame) {
        if self.deafened || self.output_lost || self.output_moving {
            *frame = [0; FRAME_SAMPLES];
        } else if let Some(&percent) = self.volumes.get(&uid) {
            gain(frame, f32::from(percent) / 100.0);
        }
    }

    pub(super) fn set_volume(&mut self, uid: u32, percent: u16) {
        if percent == 100 {
            self.volumes.remove(&uid);
        } else if self.volumes.len() < 64 {
            self.volumes
                .insert(uid, percent.min(zalor_model::MAX_PEER_VOLUME));
        }
    }

    /// One processed microphone frame while muted. Whether to say "you are muted" now.
    pub(super) fn heard_while_muted(&mut self, frame: &Frame) -> bool {
        self.muted_speech.talked(pcm_level(frame))
    }

    /// One frame of the 1-1 peer; the new state when they start or stop speaking.
    pub(super) fn peer_frame(&mut self, frame: &Frame) -> Option<bool> {
        self.peer_speech.speaking(pcm_level(frame))
    }
}

impl<A: AudioIo> CallDriver<A> {
    /// Whether our voice is held back now.
    pub(super) fn silent(&self) -> bool {
        (self.muted && !self.desk.talking) || self.held
    }

    pub(super) fn talk(&mut self, on: bool) {
        self.desk.talking = on;
        self.desk.talking_until = on.then(|| Instant::now() + TALK_LEASE);
        let silent = self.silent();
        let group = self
            .group_state
            .as_mut()
            .and_then(|g| g.audio.as_mut())
            .map(|g| &mut g.audio);
        if let Some(a) = self.media.as_mut().and_then(|m| m.audio.as_mut()).or(group) {
            a.sender.set_muted(silent);
        }
    }

    /// Mutes again when the held talk key was not heard of for [`TALK_LEASE`].
    pub(super) fn expire_talk(&mut self, now: Instant) {
        if self.desk.talking && self.desk.talking_until.is_none_or(|t| now >= t) {
            self.talk(false);
        }
    }

    /// Holds the sound back after a speaker or headset went away, and says so: it must not
    /// come out of a loudspeaker unasked.
    pub(super) fn lose_output(&mut self) {
        self.desk.output_lost = true;
        let group = self.group_state.as_ref().map(|g| g.call_id);
        let one = self.current.as_ref().and_then(|c| c.call_id);
        if let Some(call_id) = one.or(group) {
            self.emit(ClientEvent::CallUpdate(CallUpdate::OutputLost { call_id }));
        }
    }

    /// What the look at the devices found.
    pub(super) fn device_news(&mut self, news: &super::audio::DeviceNews, moving: bool) {
        self.desk.output_moving = moving;
        if news.lost {
            self.lose_output();
        }
        let call_id = self
            .current
            .as_ref()
            .and_then(|c| c.call_id)
            .or_else(|| self.group_state.as_ref().map(|g| g.call_id));
        if news.blind
            && let Some(call_id) = call_id
        {
            self.emit(ClientEvent::CallUpdate(CallUpdate::OutputUnwatched {
                call_id,
            }));
        }
    }

    pub(super) fn say_muted(&self) {
        let group = self.group_state.as_ref().map(|g| g.call_id);
        let one = self.current.as_ref().and_then(|c| c.call_id);
        if let Some(call_id) = one.or(group) {
            self.emit(ClientEvent::CallUpdate(CallUpdate::TalkingMuted {
                call_id,
            }));
        }
    }

    /// Stops (or resumes) sending the shared screen's picture: black goes out meanwhile.
    pub(super) fn pause_share(&mut self, on: bool) {
        self.desk.share_paused = on;
        self.blank_share();
    }

    /// Applies a pause to whichever capture carries the screen: a capture of its own in group
    /// calls, the camera's place in 1-1 calls.
    pub(super) fn blank_share(&mut self) {
        let on = self.desk.share_paused;
        let group = self.group.is_active();
        let Some(v) = self.video.as_ref().filter(|_| self.sharing.is_some()) else {
            return;
        };
        if let Some(u) = v.screen.as_ref().or(v.uplink.as_ref().filter(|_| !group)) {
            u.set_blank(on);
        }
    }

    pub(super) fn tile_widths(&mut self, widths: &[(u32, u32)], now: Instant) {
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            for &(uid, width) in widths.iter().take(64) {
                s.set_tile_width(uid, width, now);
            }
        }
    }
}
