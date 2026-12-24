//! The notification sound: a short two-note chime that zalor makes itself.
//!
//! The sound is generated here ([`chime_wav`]: two decaying sine tones, 660 Hz then 880 Hz), so
//! there is no audio asset to license. Playing it is left to the platform's own command-line
//! player (`pw-play`, `paplay` or `aplay` on Linux, `afplay` on macOS, PowerShell's
//! `SoundPlayer` on Windows), started on a short-lived thread, so zalor links no audio library
//! for it and the notifier never waits on audio. With no player installed the notification is
//! silent and one line is logged.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(crate) const SAMPLE_RATE: u32 = 44_100;
/// Two notes, each this long, the second starting as the first fades.
const NOTE_MS: u32 = 170;
const NOTES_HZ: [f32; 2] = [660.0, 880.0];
/// At most one chime per this long: a burst of messages is one sound.
const MIN_GAP: Duration = Duration::from_millis(1500);

/// The chime as a 16-bit mono WAV file.
pub fn chime_wav() -> Vec<u8> {
    let note_len = (SAMPLE_RATE * NOTE_MS / 1000) as usize;
    // The second note starts when the first is at half length, so they overlap a little.
    let total = note_len + note_len / 2 + note_len / 2;
    let mut samples = vec![0.0f32; total];
    for (n, hz) in NOTES_HZ.iter().enumerate() {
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

/// Plays the chime on the platform's player. Never blocks.
pub struct Chime {
    file: PathBuf,
    last: Mutex<Option<Instant>>,
}

impl Chime {
    /// Writes the WAV into `dir` (once; an existing file of the right size is reused).
    pub fn new(dir: &Path) -> std::io::Result<Self> {
        let wav = chime_wav();
        let file = dir.join("zalor-chime.wav");
        let current = std::fs::metadata(&file).map(|m| m.len());
        if current.ok() != Some(wav.len() as u64) {
            std::fs::create_dir_all(dir)?;
            std::fs::write(&file, &wav)?;
        }
        Ok(Self {
            file,
            last: Mutex::new(None),
        })
    }

    /// Plays the chime unless one played a moment ago.
    pub fn play(&self) {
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
        let commands = player_commands(&self.file);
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

#[cfg(test)]
mod tests {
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
            std::fs::metadata(&chime.file).unwrap().len() as usize,
            chime_wav().len()
        );
        assert!(Chime::new(&dir).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
