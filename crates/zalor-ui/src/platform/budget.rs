//! How much memory the caches may take. A desktop and a good phone get the usual limits; a
//! phone with little memory gets small ones ([`set_low_memory`]).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static LOW: AtomicBool = AtomicBool::new(false);
/// The longer side of the screen in pixels; 0 while unknown.
static SCREEN: AtomicU32 = AtomicU32::new(0);

/// Says that the device has little memory, and how many pixels its screen is long. Once, at
/// the start.
pub fn set_low_memory(low: bool, screen_long_side: u32) {
    LOW.store(low, Ordering::Relaxed);
    SCREEN.store(screen_long_side, Ordering::Relaxed);
    if low {
        zalor_model::limit_held_media(32 * 1024 * 1024);
    }
}

/// Under this much memory a computer gets the small limits: a machine sold with 2 GB.
#[cfg(target_os = "linux")]
const SMALL_COMPUTER_KB: u64 = 3 * 1024 * 1024;

/// Looks at how much memory this computer has (a phone is told by Android).
#[cfg(target_os = "linux")]
pub(crate) fn detect() {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    if total_kb(&info).is_some_and(|kb| kb < SMALL_COMPUTER_KB) {
        set_low_memory(true, 0);
    }
}

#[cfg(target_os = "linux")]
fn total_kb(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|l| l.starts_with("MemTotal:"))?;
    line.split_ascii_whitespace().nth(1)?.parse().ok()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn the_memory_of_a_computer_is_read() {
        let info = "MemTotal:        1958232 kB\nMemFree:          100 kB\n";
        assert_eq!(super::total_kb(info), Some(1_958_232));
        assert_eq!(super::total_kb(""), None);
    }
}

pub(crate) fn low_memory() -> bool {
    LOW.load(Ordering::Relaxed)
}

/// The cached textures of pictures: their bytes and number. A phone gets less than a desktop
/// whatever its memory: it shows fewer pictures at once.
pub(crate) fn textures() -> (usize, usize) {
    if low_memory() {
        (24 * 1024 * 1024, 120)
    } else if cfg!(target_os = "android") {
        (32 * 1024 * 1024, 300)
    } else {
        (64 * 1024 * 1024, 300)
    }
}

/// The most one sticker's sprite sheet takes as a texture.
pub(crate) fn sheet_bytes() -> usize {
    if low_memory() {
        4 * 1024 * 1024
    } else {
        8 * 1024 * 1024
    }
}

/// The longer side of a picture opened in the viewer. With little memory no more than the
/// screen shows.
pub(crate) fn full_side() -> u32 {
    const USUAL: u32 = 2048;
    match SCREEN.load(Ordering::Relaxed) {
        screen if low_memory() && screen > 0 => screen.clamp(1024, USUAL),
        _ => USUAL,
    }
}

/// Picture decoder threads: each holds a whole decoded photo while it works.
#[cfg_attr(target_arch = "wasm32", allow(dead_code, reason = "the web has none"))]
pub(crate) fn decoders() -> usize {
    if low_memory() { 1 } else { 2 }
}

/// Frame bytes kept over all animations, and how many animations.
pub(crate) fn animations() -> (usize, usize) {
    if low_memory() {
        (32 * 1024 * 1024, 8)
    } else if cfg!(target_os = "android") {
        (48 * 1024 * 1024, 24)
    } else {
        (128 * 1024 * 1024, 24)
    }
}

/// Decoded voice messages kept.
pub(crate) fn decoded_voices() -> usize {
    if low_memory() { 4 } else { 32 }
}
