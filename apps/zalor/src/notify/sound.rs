//! The sounds zalor makes itself and plays on the platform's command-line player (no audio asset
//! to license, nothing of Zalo's, no audio library linked for it).
//!
//! - The notification sound, a short two-note chime ([`chime_wav`]: two decaying sine tones,
//!   660 Hz then 880 Hz), started on a short-lived thread so the notifier never waits on audio.
//! - Call tones ([`Ringer`]): the ringtone of an incoming call and the ringback while ours
//!   rings, looped until stopped. Stopping kills the player, so the sound ends at once.
//!
//! The players are `pw-play`, `paplay` or `aplay` on Linux, `afplay` on macOS and PowerShell's
//! `SoundPlayer` on Windows. With none installed it is silent and one line is logged.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zalor_ui::desktop_prefs::SoundChoice;

pub(crate) const SAMPLE_RATE: u32 = 44_100;

/// Two notes, each this long, the second starting as the first fades.
const NOTE_MS: u32 = 170;

const NOTES_HZ: [f32; 2] = [660.0, 880.0];

/// At most one chime per this long: a burst of messages is one sound.
const MIN_GAP: Duration = Duration::from_millis(1500);

/// The "knock": the same shape, two low notes of one pitch.
const KNOCK_HZ: [f32; 2] = [330.0, 330.0];

/// The chime as a 16-bit mono WAV file.
pub fn chime_wav() -> Vec<u8> {
    notes_wav(NOTES_HZ)
}

/// The other notification sound.
pub fn knock_wav() -> Vec<u8> {
    notes_wav(KNOCK_HZ)
}

fn notes_wav(notes: [f32; 2]) -> Vec<u8> {
    let note_len = (SAMPLE_RATE * NOTE_MS / 1000) as usize;
    // The second note starts when the first is at half length, so they overlap a little.
    let total = note_len + note_len / 2 + note_len / 2;
    let mut samples = vec![0.0f32; total];
    for (n, hz) in notes.iter().enumerate() {
        let start = n * (note_len / 2);
        for i in 0..note_len {
            #[expect(clippy::cast_precision_loss, reason = "a few thousand samples")]
            let t = i as f32 / SAMPLE_RATE as f32;
            #[expect(clippy::cast_precision_loss, reason = "a few thousand samples")]
            let progress = i as f32 / note_len as f32;
            // A 5 ms fade in avoids a click, then an exponential decay.
            let attack = (t / 0.005).min(1.0);
            let envelope = attack * (-5.0 * progress).exp();
            if let Some(slot) = samples.get_mut(start + i) {
                *slot += 0.45 * envelope * (TAU * hz * t).sin();
            }
        }
    }
    wav(&samples)
}

/// `samples` (-1..=1, at [`SAMPLE_RATE`]) as a 16-bit mono WAV file.
pub(crate) fn wav(samples: &[f32]) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|s| {
            // Rounded and clamped, so the cast is exact.
            #[expect(clippy::cast_possible_truncation)]
            let v = (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
            v.to_le_bytes()
        })
        .collect();
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let mut wav = Vec::with_capacity(data.len() + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&len.to_le_bytes());
    wav.extend_from_slice(&data);
    wav
}

/// The player commands to try for the WAV at `file`, best first, as `(program, arguments)`.
pub fn player_commands(file: &Path) -> Vec<(String, Vec<String>)> {
    let path = file.to_string_lossy().into_owned();
    if cfg!(target_os = "macos") {
        vec![("afplay".into(), vec![path])]
    } else if cfg!(windows) {
        let script = format!(
            "(New-Object System.Media.SoundPlayer '{}').PlaySync()",
            path.replace('\'', "''")
        );
        vec![(
            "powershell".into(),
            vec!["-NoProfile".into(), "-Command".into(), script],
        )]
    } else {
        vec![
            ("pw-play".into(), vec![path.clone()]),
            ("paplay".into(), vec![path.clone()]),
            ("aplay".into(), vec!["-q".into(), path.clone()]),
            ("play".into(), vec!["-q".into(), path]),
        ]
    }
}

/// Plays the notification sounds on the platform's player. Never blocks.
pub struct Chime {
    first: PathBuf,
    knock: PathBuf,
    last: Mutex<Option<Instant>>,
}

impl Chime {
    /// Writes the WAVs into `dir` (once; an existing file of the right size is reused).
    pub fn new(dir: &Path) -> std::io::Result<Self> {
        let write = |name: &str, wav: Vec<u8>| -> std::io::Result<PathBuf> {
            let file = dir.join(name);
            let current = std::fs::metadata(&file).map(|m| m.len());
            if current.ok() != Some(wav.len() as u64) || std::fs::read(&file)? != wav {
                std::fs::create_dir_all(dir)?;
                std::fs::write(&file, &wav)?;
            }
            Ok(file)
        };
        Ok(Self {
            first: write("zalor-chime.wav", chime_wav())?,
            knock: write("zalor-knock.wav", knock_wav())?,
            last: Mutex::new(None),
        })
    }

    /// Plays `sound` unless one played a moment ago.
    pub fn play(&self, sound: SoundChoice) {
        let file = match sound {
            SoundChoice::Chime => &self.first,
            SoundChoice::Knock => &self.knock,
            SoundChoice::Off => return,
        };
        {
            let mut last = self
                .last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = Instant::now();
            if last.is_some_and(|t| now.duration_since(t) < MIN_GAP) {
                return;
            }
            *last = Some(now);
        }
        let commands = player_commands(file);
        let spawned = std::thread::Builder::new()
            .name("zalor-chime".into())
            .spawn(move || {
                for (program, args) in commands {
                    let status = Command::new(&program)
                        .args(&args)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    match status {
                        Ok(s) if s.success() => return,
                        Ok(s) => log::debug!("{program} exited with {s}"),
                        Err(e) => log::debug!("cannot run {program}: {e}"),
                    }
                }
                log::info!("no audio player found for the notification sound");
            });
        if let Err(e) = spawned {
            log::debug!("cannot start the chime thread: {e}");
        }
    }
}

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
    #[cfg(unix)]
    use std::sync::Arc;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicBool, Ordering};
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn the_wav_is_well_formed() {
        let wav = chime_wav();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        let riff_len = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        assert_eq!(riff_len, wav.len() - 8);
        let rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
        assert_eq!(rate, 44_100);
        assert_eq!(&wav[36..40], b"data");
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(data_len, wav.len() - 44);
        // About a quarter of a second.
        let ms = data_len / 2 * 1000 / 44_100;
        assert!((200..=400).contains(&ms), "{ms} ms");
    }

    #[test]
    fn the_chime_is_audible_and_does_not_clip() {
        let wav = chime_wav();
        let samples: Vec<i16> = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak > 5_000, "too quiet: {peak}");
        assert!(peak < 30_000, "too loud: {peak}");
        // It fades out: the last tenth is much quieter than the loudest part.
        let tail = &samples[samples.len() * 9 / 10..];
        let tail_peak = tail.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(tail_peak < peak / 4, "{tail_peak} vs {peak}");
    }

    #[test]
    fn players_are_named_for_the_platform() {
        let commands = player_commands(Path::new("/tmp/a b/chime.wav"));
        assert!(!commands.is_empty());
        // The path is one argument even with a space in it.
        assert!(
            commands
                .iter()
                .all(|(_, args)| { args.iter().any(|a| a.contains("a b")) })
        );
        if cfg!(target_os = "linux") {
            assert_eq!(commands[0].0, "pw-play");
        }
    }

    #[test]
    fn new_writes_the_file_once() {
        let dir = std::env::temp_dir().join(format!("zalor-chime-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let chime = Chime::new(&dir).unwrap();
        assert_eq!(
            std::fs::metadata(&chime.first).unwrap().len() as usize,
            chime_wav().len()
        );
        assert!(Chime::new(&dir).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
