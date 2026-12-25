//! The key store could not be used: another process keeps it, or its lock file cannot be
//! opened. It is tried again with growing pauses, and at once when the user sends again. What
//! waited for it then goes.

use std::cell::Cell;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use zalo_client::Transport;
use zalo_client::session::SecretBackend;
use zalo_e2ee::E2eeStore;

use super::{E2ee, Live, REPLACED, STORE_LOCKED, SetupStep, Vault, shared};

const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(30);
/// A try does not queue for the lock: the next one comes soon enough.
const LOOK: Duration = Duration::from_millis(20);

/// For a test: the stores whose timer is too long to be what lets their messages go.
#[cfg(test)]
pub(in crate::real) static NO_TIMER: std::sync::Mutex<Vec<std::path::PathBuf>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn test_timer(path: Option<&std::path::Path>) -> Option<Duration> {
    let slow = NO_TIMER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let slow = path.is_some_and(|p| slow.iter().any(|s| s == p));
    slow.then_some(Duration::from_secs(3600))
}

pub(in crate::real) async fn watch<T: Transport + 'static>(
    live: Arc<Live<T>>,
    keyring: Option<Arc<dyn SecretBackend>>,
) {
    let mut pause = FIRST;
    let release = shared::Release::default();
    // Off after a release that did not help, until the timer: it is not asked about again and
    // again.
    let mut listen = true;
    loop {
        if !live.e2ee.busy() && !live.outbox.holds_for_store() {
            pause = FIRST;
            listen = true;
            live.outbox.held_back.notified().await;
            continue;
        }
        if listen && let Some(path) = live.e2ee.path.as_deref() {
            release.wait_for(path);
        }
        #[cfg(test)]
        let timer = test_timer(live.e2ee.path.as_deref()).unwrap_or(pause);
        #[cfg(not(test))]
        let timer = pause;
        tokio::select! {
            () = tokio::time::sleep(timer) => {
                pause = (pause * 2).min(LONGEST);
                listen = true;
            }
            () = release.freed.notified() => listen = false,
            () = live.outbox.try_now.notified() => {}
        }
        let (e2ee, uid, keyring) = (live.e2ee.clone(), live.uid.clone(), keyring.clone());
        let was_busy = e2ee.busy();
        let free = tokio::task::spawn_blocking(move || {
            if was_busy {
                e2ee.reopen(&uid, keyring.as_deref())
            } else {
                e2ee.store().is_current()
            }
        })
        .await
        .unwrap_or(false);
        if !free {
            continue;
        }
        if was_busy {
            log::info!("e2ee: the key store is free; opened");
            super::opened_late(&live);
        }
        live.outbox.release_holds(&live);
    }
}

impl E2ee {
    /// Opens a store that could not be opened so far, if it can be now. Blocks.
    pub(super) fn reopen(&self, uid: &str, keyring: Option<&dyn SecretBackend>) -> bool {
        let Some(path) = self.path.as_deref() else {
            return false;
        };
        let mut gate = shared::Gate::default();
        if !gate.lock(path, LOOK) {
            return false;
        }
        let (mut store, vault) = super::load(Some(path), uid, keyring);
        let seen = gate.stamp().unwrap_or_default();
        gate.unlock();
        let locked = matches!(vault, Vault::Locked);
        let learned = {
            let mut kept = self.store.lock().unwrap_or_else(PoisonError::into_inner);
            let learned = keep_marks(&kept.store, &mut store);
            let replaced = store.setup.replaced.then_some(REPLACED);
            self.set_blocked(locked.then_some(STORE_LOCKED).or(replaced));
            if store.setup.awaiting_phone && store.local.as_ref().is_some_and(|l| l.registered) {
                self.set_step(SetupStep::WaitingForPhone);
            }
            *kept = shared::Kept {
                store,
                gate,
                seen: Cell::new(seen),
            };
            // Last, and with the store still held: from here the file is written.
            let _ = self.vault.set(vault);
            learned
        };
        if learned {
            let store = self.store();
            self.save(&store);
        }
        true
    }
}

/// What arrived while the store was not open and must not be forgotten with the copy that
/// held it: which chats are encrypted, and which wait for the user because they no longer
/// are. Returns whether `store` changed.
fn keep_marks(meanwhile: &E2eeStore, store: &mut E2eeStore) -> bool {
    let mut changed = false;
    for (uid, peer) in &meanwhile.peers {
        changed |= !store.is_peer(uid);
        let kept = store.peers.entry(uid.clone()).or_default();
        for (device, id) in &peer.devices {
            kept.devices.entry(*device).or_insert(*id);
        }
    }
    for group in meanwhile.groups().keys() {
        changed |= store.learn_group(group);
    }
    for (chat, notice) in meanwhile.trust.notices() {
        if notice.off {
            changed |= store.trust.set_off(chat);
        }
    }
    changed
}
