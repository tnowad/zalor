//! What the desktop does for the length of a call: [`CallMedia`].
//!
//! Created when a call's media starts and dropped when it stops, so every way a call can end
//! (hang-up, the peer leaving, a failed relay, a panic that unwinds the call task, the account
//! signing out) goes through `Drop`:
//!
//! - the screen and the system are kept awake ([`crate::media::inhibit`]), and
//! - with "Pause media during calls" on (the default), other MPRIS players that are playing are
//!   paused, and resumed afterwards if they are still paused ([`mpris`]).
//!
//! Both run on a thread of their own, so starting and ending a call never waits for D-Bus.

pub mod inhibit;
#[cfg(target_os = "linux")]
pub mod mpris;
#[cfg(target_os = "linux")]
mod players;

use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

/// Held for the length of a call.
#[derive(Debug)]
pub struct CallMedia {
    _awake: inhibit::Guard,
    /// Dropping the sender ends the media pause thread, which resumes the players.
    _pause: Option<(Sender<()>, JoinHandle<()>)>,
}

impl CallMedia {
    /// Starts the call's desktop side. `pause_others`: the setting "Pause media during calls".
    pub fn start(pause_others: bool) -> Self {
        Self {
            _awake: inhibit::hold(zalor_ui::i18n::t("system.in_call")),
            _pause: pause_others.then(pause_thread).flatten(),
        }
    }
}

#[cfg(target_os = "linux")]
fn pause_thread() -> Option<(Sender<()>, JoinHandle<()>)> {
    use std::sync::mpsc;
    use std::thread;

    use crate::media::players::{SessionPlayers, pause_others, resume};

    let (stop, wait) = mpsc::channel::<()>();
    let spawned = thread::Builder::new()
        .name("zalor-call-media".into())
        .spawn(move || {
            let Some(players) = SessionPlayers::connect() else {
                return;
            };
            let paused = pause_others(&players, &crate::media::mpris::own_name());
            if !paused.is_empty() {
                log::info!("call: paused other media players: {paused:?}");
            }
            // Until the call's media stops (the sender is dropped).
            let _ = wait.recv();
            resume(&players, &paused);
        });
    match spawned {
        Ok(handle) => Some((stop, handle)),
        Err(e) => {
            log::warn!("call: cannot start the media pause thread: {e}");
            None
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn pause_thread() -> Option<(Sender<()>, JoinHandle<()>)> {
    None
}
