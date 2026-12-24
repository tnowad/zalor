//! Call tones: the ringtone of an incoming call and the ringback while ours rings.
//!
//! Both are sine tones zalor makes itself (no audio asset, nothing of Zalo's), written as WAV
//! files and looped on the platform's command-line player ([`crate::sound::player_commands`])
//! until stopped. Stopping kills the player, so the sound ends at once.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::sound::{SAMPLE_RATE, player_commands, wav};

/// Which tone to loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Someone calls us.
    Ringtone,
    /// Our call rings the other side.
    Ringback,
}

/// The longest a tone loops, in case nothing stops it: longer than any call rings.
const MAX_RING: Duration = Duration::from_secs(75);
const POLL: Duration = Duration::from_millis(30);

/// One part of a tone: a frequency (0: silence) for some milliseconds.
type Part = (f32, u32);

/// A rising four-note figure, twice, then a rest.
const RINGTONE: &[Part] = &[
    (587.0, 130),
    (740.0, 130),
    (880.0, 130),
    (1175.0, 260),
    (0.0, 150),
    (587.0, 130),
    (740.0, 130),
    (880.0, 130),
    (1175.0, 260),
    (0.0, 1300),
];
/// The usual telephone ringback: 425 Hz, one second on, three off.
const RINGBACK: &[Part] = &[(425.0, 1000), (0.0, 3000)];

impl Tone {
    fn parts(self) -> &'static [Part] {
        match self {
            Self::Ringtone => RINGTONE,
            Self::Ringback => RINGBACK,
        }
    }

    fn amplitude(self) -> f32 {
        match self {
            Self::Ringtone => 0.45,
            Self::Ringback => 0.2,
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Self::Ringtone => "zalor-ringtone.wav",
            Self::Ringback => "zalor-ringback.wav",
        }
    }

    /// One turn of the loop as a 16-bit mono WAV file.
    pub fn wav(self) -> Vec<u8> {
        let mut samples = Vec::new();
        for &(hz, ms) in self.parts() {
            let len = (SAMPLE_RATE * ms / 1000) as usize;
            for i in 0..len {
                #[expect(clippy::cast_precision_loss, reason = "a few seconds of samples")]
                let (t, left) = (
                    i as f32 / SAMPLE_RATE as f32,
                    (len - i) as f32 / SAMPLE_RATE as f32,
                );
                // 8 ms fades at both ends, so the notes do not click.
                let envelope = (t / 0.008).min(1.0) * (left / 0.008).min(1.0);
                let v = if hz > 0.0 {
                    self.amplitude() * envelope * (TAU * hz * t).sin()
                } else {
                    0.0
                };
                samples.push(v);
            }
        }
        wav(&samples)
    }
}

/// Loops tones on the platform's player. Never blocks.
pub struct Ringer {
    dir: PathBuf,
    playing: Option<(Tone, Arc<AtomicBool>)>,
}

impl Ringer {
    /// Its WAV files go into `dir` as they are first needed.
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            playing: None,
        }
    }

    /// Loops `tone` until the next call; `None` is silence.
    pub fn set(&mut self, tone: Option<Tone>) {
        if self.playing.as_ref().map(|(t, _)| *t) == tone {
            return;
        }
        if let Some((_, stop)) = self.playing.take() {
            stop.store(true, Ordering::Relaxed);
        }
        let Some(tone) = tone else { return };
        let file = match self.write(tone) {
            Ok(file) => file,
            Err(e) => {
                log::warn!("cannot write the call tone: {e}");
                return;
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-ringer".into())
            .spawn(move || ring(&player_commands(&file), &flag));
        match spawned {
            Ok(_) => self.playing = Some((tone, stop)),
            Err(e) => log::warn!("cannot start the ringer thread: {e}"),
        }
    }

    fn write(&self, tone: Tone) -> std::io::Result<PathBuf> {
        let file = self.dir.join(tone.file_name());
        let wav = tone.wav();
        if std::fs::metadata(&file).map(|m| m.len()).ok() != Some(wav.len() as u64) {
            std::fs::create_dir_all(&self.dir)?;
            std::fs::write(&file, wav)?;
        }
        Ok(file)
    }
}

impl Drop for Ringer {
    fn drop(&mut self) {
        self.set(None);
    }
}

/// Plays the file again and again with the first player that works, until `stop`.
fn ring(commands: &[(String, Vec<String>)], stop: &AtomicBool) {
    let since = Instant::now();
    let done = || stop.load(Ordering::Relaxed) || since.elapsed() >= MAX_RING;
    for (program, args) in commands {
        while !done() {
            let child = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match child.map(|c| wait(c, &done)) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    log::debug!("cannot run {program}: {e}");
                    break;
                }
            }
        }
        if done() {
            return;
        }
    }
    log::info!("no audio player found for the call tone");
}

/// Waits for the player, killing it when `done`. `false`: it failed on its own.
fn wait(mut child: Child, done: &dyn Fn() -> bool) -> bool {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if done() => {
                let _ = child.kill();
                let _ = child.wait();
                return true;
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tones_are_audible_loops_with_a_rest() {
        for tone in [Tone::Ringtone, Tone::Ringback] {
            let wav = tone.wav();
            let samples: Vec<i16> = wav[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect();
            let ms = samples.len() * 1000 / SAMPLE_RATE as usize;
            assert!((2000..=5000).contains(&ms), "{ms} ms");
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!((5_000..30_000).contains(&peak), "{peak}");
            // It ends in silence, so the loop has a rest.
            assert!(samples[samples.len() - 4000..].iter().all(|s| *s == 0));
        }
        assert_ne!(Tone::Ringtone.wav(), Tone::Ringback.wav());
    }

    #[cfg(unix)]
    #[test]
    fn stopping_kills_the_player() {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let commands = vec![("sleep".to_owned(), vec!["30".to_owned()])];
        let thread = std::thread::spawn(move || ring(&commands, &flag));
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
