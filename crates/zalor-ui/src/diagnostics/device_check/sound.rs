//! The check's sounds: a recording played back, and a clip that goes on behind other apps
//! under the system's media controls, as a voice message does.

use std::sync::{Mutex, MutexGuard, PoisonError};

use zalor_audio::{Pcm, Player, Remote};
use zalor_model::media_hub::MediaControl;

/// Its number on the media hub: no voice message has it.
pub(super) const CLIP_ID: u64 = u64::MAX - 7;

static CLIP: Mutex<Option<Remote>> = Mutex::new(None);

fn clip() -> MutexGuard<'static, Option<Remote>> {
    CLIP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The clip that plays or is paused, for the media controls.
pub(crate) fn background_clip() -> Option<(Remote, u64)> {
    clip()
        .as_ref()
        .filter(|c| c.is_playing() || c.position_ms() > 0)
        .map(|c| (c.clone(), CLIP_ID))
}

/// A media button pressed while the clip is what plays. False: there is no clip.
pub(crate) fn take_control(control: &MediaControl) -> bool {
    let Some((audio, _)) = background_clip() else {
        return false;
    };
    match control {
        MediaControl::Play => audio.play(),
        MediaControl::Pause => audio.pause(),
        MediaControl::PlayPause if audio.is_playing() => audio.pause(),
        MediaControl::PlayPause => audio.play(),
        MediaControl::Stop => audio.stop(),
        MediaControl::SeekTo(ms) => audio.seek_ms(*ms),
        MediaControl::SeekBy(_) => {}
    }
    true
}

/// Half a minute of a soft tone once a second: long enough to leave the app and try the
/// buttons.
pub(super) fn beeps() -> Pcm {
    const RATE: u32 = 24_000;
    let samples = (0..RATE * 30)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "under 30 s of samples")]
            let s = i as f32 / RATE as f32;
            let part = s.fract();
            let envelope = ((part.min(0.25 - part)) * 40.0).clamp(0.0, 1.0);
            (s * 587.33 * std::f32::consts::TAU).sin() * 0.2 * envelope
        })
        .collect();
    Pcm {
        rate: RATE,
        channels: 1,
        samples,
    }
}

/// Plays `pcm` from the start; `None` when no output opens.
pub(super) fn play(pcm: Pcm) -> Option<Player> {
    let mut player = Player::new(zalor_audio::default_output());
    player.load(pcm);
    player.play().ok()?;
    Some(player)
}

/// Makes `player` the clip under the media controls, or none.
pub(super) fn offer(player: Option<&Player>) {
    *clip() = player.and_then(Player::remote);
}
