//! Whether the system asks to save power or data, so videos do not play by themselves then:
//! `NetworkManager`'s metered flag and the power profile, asked every half minute on a thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};

static RESTRICTED: AtomicBool = AtomicBool::new(false);
const EVERY: Duration = Duration::from_secs(30);

fn restricted() -> bool {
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
    let poll = || {
        let Ok(bus) = Connection::system() else {
            return;
        };
        loop {
            RESTRICTED.store(ask(&bus), Ordering::Relaxed);
            std::thread::sleep(EVERY);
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
    #[test]
    fn metered_is_yes_or_a_guess_of_yes() {
        let yes: Vec<u32> = (0..5).filter(|v| super::metered(*v)).collect();
        assert_eq!(yes, [1, 3]);
    }
}
