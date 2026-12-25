//! Whether the system asks to save power or data, so videos do not play by themselves then:
//! `NetworkManager`'s metered flag and the power profile, asked on a thread when the answer is
//! wanted and the last one is half a minute old. Nothing wakes while no video is shown. An
//! answer older than [`TOO_OLD`] says nothing: nothing plays by itself until there is a new one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};

static RESTRICTED: AtomicBool = AtomicBool::new(false);
const EVERY: Duration = Duration::from_secs(30);
/// An answer of this age may be of another network.
const TOO_OLD: Duration = Duration::from_secs(60);
static ASKED: Mutex<Option<Asked>> = Mutex::new(None);

struct Asked {
    /// Wakes the thread that asks.
    poke: Sender<()>,
    at: Instant,
    /// When the last answer came.
    answered: Option<Instant>,
    /// Somebody was told "restricted" for want of a new answer: the window is drawn again when
    /// it comes.
    waited_for: bool,
}

/// The last answer; an old one is asked for again, without waiting for it. Restricted while
/// there is no recent one.
fn restricted() -> bool {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(asked) = asked.as_mut() else {
        return false;
    };
    if asked.at.elapsed() >= EVERY {
        asked.at = Instant::now();
        asked.poke.send(()).ok();
    }
    if asked.answered.is_none_or(|t| t.elapsed() >= TOO_OLD) {
        asked.waited_for = true;
        return true;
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

/// Keeps the answer; whether somebody was waiting for it.
fn answer(restricted: bool) -> bool {
    RESTRICTED.store(restricted, Ordering::Relaxed);
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    asked.as_mut().is_some_and(|asked| {
        asked.answered = Some(Instant::now());
        std::mem::take(&mut asked.waited_for)
    })
}

/// No answer will ever come (no system bus, as in the Flatpak): nothing is held back.
fn give_up() {
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Starts asking, and tells the UI where to read the answer.
pub(crate) fn watch(waker: &zalor_ui::Waker) {
    let waker = waker.clone();
    zalor_ui::set_autoplay_restriction(restricted);
    let (poke, pokes) = mpsc::channel();
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Asked {
        poke,
        at: Instant::now(),
        answered: None,
        waited_for: false,
    });
    let drawn = waker.clone();
    let poll = move || {
        let Ok(bus) = Connection::system() else {
            give_up();
            // What was held back may play now.
            waker.wake();
            return;
        };
        loop {
            if answer(ask(&bus)) {
                waker.wake();
            }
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
        give_up();
        drawn.wake();
    }
}

#[cfg(test)]
mod tests {
    /// The thread behind it is woken once per half minute of use, and never without use; an
    /// answer too old to trust holds videos back until there is a new one.
    #[test]
    fn an_old_answer_is_asked_for_again_and_not_trusted() {
        let (poke, pokes) = std::sync::mpsc::channel();
        let now = std::time::Instant::now();
        *super::ASKED.lock().unwrap() = Some(super::Asked {
            poke,
            at: now,
            answered: None,
            waited_for: false,
        });
        assert!(!super::answer(false), "nobody asked yet");
        for _ in 0..100 {
            assert!(!super::restricted());
        }
        assert_eq!(pokes.try_iter().count(), 0);
        let Some(old) = now.checked_sub(super::TOO_OLD) else {
            return;
        };
        {
            let mut asked = super::ASKED.lock().unwrap();
            let asked = asked.as_mut().unwrap();
            (asked.at, asked.answered) = (old, Some(old));
        }
        for _ in 0..100 {
            assert!(super::restricted());
        }
        assert_eq!(pokes.try_iter().count(), 1);
        assert!(super::answer(false), "somebody waits for it");
        assert!(!super::restricted());
        // Without a bus there is never an answer: nothing is held back.
        super::ASKED.lock().unwrap().as_mut().unwrap().answered = None;
        assert!(super::restricted());
        super::give_up();
        assert!(!super::restricted());
    }

    #[test]
    fn metered_is_yes_or_a_guess_of_yes() {
        let yes: Vec<u32> = (0..5).filter(|v| super::metered(*v)).collect();
        assert_eq!(yes, [1, 3]);
    }
}
