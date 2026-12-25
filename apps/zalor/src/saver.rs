//! Whether the system asks to save power or data, so videos do not play by themselves then:
//! `NetworkManager`'s metered flag and the power profile, asked on a thread when the answer is
//! wanted and the last one is half a minute old. Nothing wakes while no video is shown.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};

static RESTRICTED: AtomicBool = AtomicBool::new(false);
const EVERY: Duration = Duration::from_secs(30);
/// Who to poke, and when it was last done.
static ASKED: Mutex<Option<(Sender<()>, Instant)>> = Mutex::new(None);

/// The last answer; an old one is asked for again, without waiting for it.
fn restricted() -> bool {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((poke, at)) = asked.as_mut()
        && at.elapsed() >= EVERY
    {
        *at = Instant::now();
        poke.send(()).ok();
    }
    RESTRICTED.load(Ordering::Relaxed)
}

/// `NetworkManager`'s `NMMetered`: yes, or guessed yes.
fn metered(value: u32) -> bool {
    matches!(value, 1 | 3)
}

fn ask(bus: &Connection) -> bool {
    let nm = "org.freedesktop.NetworkManager";
    let data = Proxy::new(bus, nm, "/org/freedesktop/NetworkManager", nm)
        .and_then(|p| p.get_property::<u32>("Metered"))
        .is_ok_and(metered);
    // The daemon's newer name, then the one older systems have.
    let power = [
        (
            "org.freedesktop.UPower.PowerProfiles",
            "/org/freedesktop/UPower/PowerProfiles",
        ),
        ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
    ]
    .iter()
    .find_map(|(name, path)| {
        Proxy::new(bus, *name, *path, *name)
            .and_then(|p| p.get_property::<String>("ActiveProfile"))
            .ok()
    });
    data || power.as_deref() == Some("power-saver")
}

/// Starts asking, and tells the UI where to read the answer.
pub(crate) fn watch() {
    zalor_ui::set_autoplay_restriction(restricted);
    let (poke, pokes) = mpsc::channel();
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some((poke, Instant::now()));
    let poll = move || {
        let Ok(bus) = Connection::system() else {
            return;
        };
        loop {
            RESTRICTED.store(ask(&bus), Ordering::Relaxed);
            if pokes.recv().is_err() {
                return;
            }
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("zalor-saver".into())
        .spawn(poll)
    {
        log::warn!("cannot watch for power and data saving: {e}");
    }
}

#[cfg(test)]
mod tests {
    /// The thread behind it is woken once per half minute of use, and never without use.
    #[test]
    fn an_answer_is_asked_for_again_only_when_it_is_old() {
        let (poke, pokes) = std::sync::mpsc::channel();
        let now = std::time::Instant::now();
        *super::ASKED.lock().unwrap() = Some((poke, now));
        for _ in 0..100 {
            super::restricted();
        }
        assert_eq!(pokes.try_iter().count(), 0);
        let Some(old) = now.checked_sub(super::EVERY) else {
            return;
        };
        super::ASKED.lock().unwrap().as_mut().unwrap().1 = old;
        for _ in 0..100 {
            super::restricted();
        }
        assert_eq!(pokes.try_iter().count(), 1);
    }

    #[test]
    fn metered_is_yes_or_a_guess_of_yes() {
        let yes: Vec<u32> = (0..5).filter(|v| super::metered(*v)).collect();
        assert_eq!(yes, [1, 3]);
    }
}
