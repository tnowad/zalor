//! "Read aloud" with the system's own voice: speech-dispatcher's `spd-say` on Linux, `say` on
//! macOS, the .NET speech synthesizer through PowerShell on Windows. The message text is never
//! part of a command line the shell reads: it is an argument after `--`, or standard input.

use std::process::{Child, Command, Stdio};

use zalor_ui::Speech;

#[derive(Default)]
pub struct Speaker {
    child: Option<Child>,
    /// Whether the system has a voice, checked once.
    available: Option<bool>,
}

impl Speaker {
    pub fn status(&mut self) -> Speech {
        if !*self.available.get_or_insert_with(available) {
            return Speech::Unavailable;
        }
        match self.child.as_mut().map(Child::try_wait) {
            Some(Ok(None)) => Speech::Speaking,
            _ => {
                self.child = None;
                Speech::Idle
            }
        }
    }

    /// Reads `text` aloud, stopping whatever is being read; `None` only stops.
    pub fn speak(&mut self, text: Option<&str>) {
        self.stop();
        let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
            return;
        };
        match start(text) {
            Ok(child) => self.child = Some(child),
            Err(e) => log::warn!("read aloud failed: {e}"),
        }
    }

    fn stop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        // speech-dispatcher goes on speaking after its client dies: tell it to cancel.
        #[cfg(target_os = "linux")]
        if let Ok(mut cancel) = Command::new("spd-say").arg("-C").spawn() {
            let _ = cancel.wait();
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The language of `text` as far as picking a voice goes: Vietnamese when it has Vietnamese
/// letters.
#[cfg(any(target_os = "linux", test))]
fn language(text: &str) -> &'static str {
    let vietnamese = text.chars().any(|c| {
        matches!(c.to_lowercase().next(), Some('ă' | 'đ' | 'ơ' | 'ư'))
            || ('\u{1EA0}'..='\u{1EF9}').contains(&c)
    });
    if vietnamese { "vi" } else { "en" }
}

#[cfg(target_os = "linux")]
fn available() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join("spd-say").is_file()))
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn available() -> bool {
    true
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn available() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn start(text: &str) -> std::io::Result<Child> {
    Command::new("spd-say")
        .args(["-w", "-l", language(text), "--"])
        .arg(text)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

#[cfg(not(target_os = "linux"))]
fn start(text: &str) -> std::io::Result<Child> {
    use std::io::Write as _;
    let mut command = if cfg!(target_os = "windows") {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "[Console]::InputEncoding=[Text.Encoding]::UTF8; Add-Type -AssemblyName System.Speech; \
             (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak([Console]::In.ReadToEnd())",
        ]);
        c
    } else {
        Command::new("say")
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(text.as_bytes())?;
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vietnamese_is_told_from_english() {
        assert_eq!(language("Chiều nay đi đâu?"), "vi");
        assert_eq!(language("see you at five, café"), "en");
    }
}
