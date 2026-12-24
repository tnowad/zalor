//! Setting this computer up for encrypted chats (`docs/re/e2ee.md` §2.3, §3): new keys (ws
//! 540), then 541/543 with the account's other devices, then the phone's answer (544).
//!
//! It runs only when the user confirmed it ([`Command::E2eeSetup`](zalor_model::Command)), or
//! with `ZALOR_E2EE=register` (development). What must survive the app ending in the middle is
//! in the key store: the keys are written there **before** they are sent, so an answer that
//! never came is settled at the next connection with 564, and the wait for the phone goes on.

use std::sync::atomic::Ordering;

use zalor_model::Timestamp;
use zalor_model::e2ee::{E2eeSetup, SetupCommand, SetupKeys, SetupProblem, SetupStep};

use super::{
    Arc, ClientEvent, E2ee, Live, LocalIdentity, OsRng, RealtimeHandle, STORE_LOCKED, Transport,
    Vault, apply_list, cmd, device, emit_statuses, fetch_groups, fetch_list, map, protocol, reach,
    registered,
};

// zalor's own limits, not Zalo's: every registration makes the account's contacts rebuild
// their sessions.
const GAP_MS: i64 = 10 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const PER_DAY: usize = 3;

/// When keys may be sent again, or `None` when they may be now. `attempts` in ms.
fn not_before(attempts: &[i64], now: i64) -> Option<i64> {
    // A time ahead of the clock (it was set back) counts as now: setting it back does not
    // lift the limits. The caller stores it so, and the wait is never longer than they say.
    let recent: Vec<i64> = attempts
        .iter()
        .map(|t| (*t).min(now))
        .filter(|t| now.saturating_sub(*t) < DAY_MS)
        .collect();
    let gap = recent.iter().max().map(|last| last.saturating_add(GAP_MS));
    let day = (recent.len() >= PER_DAY)
        .then(|| {
            recent
                .iter()
                .min()
                .map(|first| first.saturating_add(DAY_MS))
        })
        .flatten();
    gap.into_iter().chain(day).max().filter(|t| *t > now)
}

impl E2ee {
    pub(super) fn step(&self) -> SetupStep {
        *self
            .step
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn set_step(&self, step: SetupStep) {
        *self
            .step
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = step;
    }

    fn snapshot(&self) -> E2eeSetup {
        let keys = if self.blocked() == Some(STORE_LOCKED) {
            SetupKeys::Locked
        } else {
            let store = self.store();
            if store.setup.replaced {
                SetupKeys::Replaced
            } else if store.local.as_ref().is_some_and(|l| l.registered) {
                let at = store.setup.registered_at;
                let mut devices = store.my_devices.clone();
                devices.sort_unstable();
                devices.dedup();
                SetupKeys::Registered {
                    since: (at > 0).then(|| Timestamp::from_millis(at)),
                    devices,
                }
            } else {
                SetupKeys::None
            }
        };
        E2eeSetup {
            keys,
            step: self.step(),
        }
    }
}

/// Tells the model where setting up stands.
pub(super) fn announce<T: Transport + 'static>(live: &Live<T>) {
    live.emit(ClientEvent::E2eeSetup(live.e2ee.snapshot()));
}

/// Releases the one-request-at-a-time flag, also when the task is dropped.
struct Busy<'a>(&'a E2ee);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.setting_up.store(false, Ordering::SeqCst);
    }
}

/// What the user confirmed. A second request while one is under way does nothing.
pub(in crate::real) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: SetupCommand) {
    tokio::spawn(async move { run(&live, command).await });
}

pub(super) async fn run<T: Transport + 'static>(live: &Live<T>, command: SetupCommand) {
    if live.e2ee.setting_up.swap(true, Ordering::SeqCst) {
        return;
    }
    let busy = Busy(&live.e2ee);
    let _work = live.e2ee.work.lock().await;
    live.e2ee.set_step(match command {
        SetupCommand::Register => SetupStep::Sending,
        SetupCommand::AskPhone => SetupStep::AskingPhone,
    });
    announce(live);
    let end = match command {
        SetupCommand::Register => register(live).await,
        SetupCommand::AskPhone => ask(live).await,
    };
    live.e2ee.set_step(end);
    drop(busy);
    emit_statuses(live);
}

/// Where a computer that needs nothing stands.
fn resting<T: Transport + 'static>(live: &Live<T>) -> SetupStep {
    if live.e2ee.store().setup.awaiting_phone {
        SetupStep::WaitingForPhone
    } else {
        SetupStep::Idle
    }
}

async fn register<T: Transport + 'static>(live: &Live<T>) -> SetupStep {
    if registered(live) {
        return resting(live);
    }
    // A phone has no keyring: without sealed storage the keys would lie in a plain file.
    let unsealed = cfg!(target_os = "android") && !matches!(live.e2ee.vault, Vault::Sealed(_));
    // Keys that would not outlive this process, or that another one with its own copy of the
    // store would write over, are not sent.
    let unkept = live.e2ee.path.is_none() || !live.outbox.owns_account();
    if unkept || unsealed || matches!(live.e2ee.vault, Vault::Locked) {
        return SetupStep::Failed(SetupProblem::Storage);
    }
    let Some(rt) = live.e2ee.realtime() else {
        return SetupStep::Failed(SetupProblem::Offline);
    };
    if live.e2ee.store().setup.pending.is_some() {
        // An earlier send without an answer: keys are not sent again before it is settled.
        match settle(live, &rt, true).await {
            Settled::Taken => return ask_phone(live, &rt).await,
            Settled::NotTaken => {}
            Settled::Unknown => return SetupStep::Failed(SetupProblem::NoAnswer),
        }
    }
    let now = map::now().millis();
    let local = LocalIdentity::generate(&mut OsRng, device::PC, now);
    let stored = live.fence.write(|| {
        let mut store = live.e2ee.store();
        let attempts = &mut store.setup.attempts;
        let ahead = attempts.iter().any(|t| *t > now);
        for t in attempts.iter_mut() {
            *t = (*t).min(now);
        }
        if let Some(at) = not_before(attempts, now) {
            if ahead {
                live.e2ee.save(&store);
            }
            return Err(SetupProblem::TooSoon(Timestamp::from_millis(at)));
        }
        store
            .setup
            .attempts
            .retain(|t| now.saturating_sub(*t) < DAY_MS);
        store.setup.attempts.push(now);
        store.setup.pending = Some(local.clone());
        live.e2ee.save(&store);
        if live.e2ee.unwritten.load(Ordering::SeqCst) {
            store.setup.pending = None;
            store.setup.attempts.pop();
            return Err(SetupProblem::Storage);
        }
        Ok(())
    });
    match stored {
        Some(Ok(())) => {}
        Some(Err(problem)) => return SetupStep::Failed(problem),
        None => return SetupStep::Idle,
    }
    log::info!("e2ee: registering this computer's encryption keys");
    let answer = rt
        .request(
            cmd::SUBMIT_BUNDLE,
            0,
            protocol::submit_bundle_body(&local, true),
        )
        .await;
    match answer.as_ref().map(protocol::parse_submit_bundle) {
        // An answer that says nothing about them is no answer.
        Ok(Ok(_)) if answer.as_ref().is_ok_and(protocol::has_result) => {
            if !adopt(live, local) {
                return SetupStep::Idle;
            }
        }
        Ok(Err(code)) => {
            log::warn!("e2ee: the server refused the keys (error {code})");
            live.fence.write(|| {
                let mut store = live.e2ee.store();
                store.setup.pending = None;
                live.e2ee.save(&store);
            });
            return SetupStep::Failed(SetupProblem::Refused(code));
        }
        Ok(Ok(_)) => {
            log::warn!("e2ee: an unreadable answer to the new keys");
            if !matches!(settle(live, &rt, false).await, Settled::Taken) {
                return SetupStep::Failed(SetupProblem::NoAnswer);
            }
        }
        Err(e) => {
            log::warn!("e2ee: no answer to the new keys: {e}");
            // Not taken back on "no such keys": the server may still be working on them.
            if !matches!(settle(live, &rt, false).await, Settled::Taken) {
                return SetupStep::Failed(SetupProblem::NoAnswer);
            }
        }
    }
    ask_phone(live, &rt).await
}

/// The server has `local`: it becomes this computer's identity. `false`: this sign-in has
/// ended, and the next one settles it.
fn adopt<T: Transport + 'static>(live: &Live<T>, mut local: LocalIdentity) -> bool {
    local.registered = true;
    live.fence
        .write(|| {
            let mut store = live.e2ee.store();
            // New keys: every old session is void. Which chats are encrypted, and what is
            // remembered of other people's keys, stay.
            store.reset_identity(local);
            store.setup.registered_at = map::now().millis();
            store.setup.awaiting_phone = true;
            store.setup.ask_owed = true;
            live.e2ee.save(&store);
            drop(store);
            live.e2ee.set_blocked(None);
        })
        .is_some()
}

enum Settled {
    Taken,
    NotTaken,
    Unknown,
}

/// Asks (564) whether the server has the keys that were sent without an answer. With
/// `forget`, keys it does not have are dropped.
async fn settle<T: Transport + 'static>(
    live: &Live<T>,
    rt: &RealtimeHandle,
    forget: bool,
) -> Settled {
    let Some(pending) = live.e2ee.store().setup.pending.clone() else {
        return Settled::NotTaken;
    };
    let answer = rt
        .request(cmd::GET_KEY_ID, 0, protocol::get_key_id_body(device::PC))
        .await;
    match answer.as_ref().map(protocol::parse_key_id) {
        Ok(Ok(Some((server, _)))) if server == pending.registration_id => {
            if adopt(live, pending) {
                Settled::Taken
            } else {
                Settled::Unknown
            }
        }
        Ok(Ok(_)) => {
            if forget {
                live.fence.write(|| {
                    let mut store = live.e2ee.store();
                    store.setup.pending = None;
                    live.e2ee.save(&store);
                });
            }
            Settled::NotTaken
        }
        _ => Settled::Unknown,
    }
}

/// At a new connection: what an earlier run left unsettled. Returns whether it was taken (the
/// phone has then been asked).
pub(super) async fn resume<T: Transport + 'static>(live: &Live<T>, rt: &RealtimeHandle) -> bool {
    // Only the process that has the account: another one's request may be on its way.
    if !live.outbox.owns_account() || live.e2ee.store().setup.pending.is_none() {
        return false;
    }
    let _work = live.e2ee.work.lock().await;
    // A request made meanwhile has settled it.
    if live.e2ee.store().setup.pending.is_none() {
        return false;
    }
    match settle(live, rt, true).await {
        Settled::Taken => {}
        // Settled: what was said about the missing answer no longer holds.
        Settled::NotTaken => {
            live.e2ee.set_step(SetupStep::Idle);
            return false;
        }
        Settled::Unknown => return false,
    }
    let step = ask_phone(live, rt).await;
    live.e2ee.set_step(step);
    true
}

/// The app ended (or the connection did) between the server taking the new keys and the
/// phone being told: ask it, once. The mark is cleared before asking, so no restart repeats
/// this; after that "Ask again" is the way.
pub(super) async fn ask_owed<T: Transport + 'static>(live: &Live<T>, rt: &RealtimeHandle) {
    if !live.outbox.owns_account() || !live.e2ee.store().setup.ask_owed {
        return;
    }
    let _work = live.e2ee.work.lock().await;
    {
        let mut store = live.e2ee.store();
        // A request made meanwhile has told it.
        if !(store.setup.ask_owed && store.setup.awaiting_phone) {
            return;
        }
        store.setup.ask_owed = false;
        live.e2ee.save(&store);
    }
    if live.e2ee.unwritten.load(Ordering::SeqCst) {
        return;
    }
    let step = ask_phone(live, rt).await;
    live.e2ee.set_step(step);
}

async fn ask<T: Transport + 'static>(live: &Live<T>) -> SetupStep {
    if !registered(live) {
        return SetupStep::Idle;
    }
    match live.e2ee.realtime() {
        Some(rt) => ask_phone(live, &rt).await,
        None => SetupStep::Failed(SetupProblem::Offline),
    }
}

/// 541/543 with the account's other devices, then the list of encrypted chats.
async fn ask_phone<T: Transport + 'static>(live: &Live<T>, rt: &RealtimeHandle) -> SetupStep {
    let uid = live.uid.clone();
    // Init messages even where a session is already there: the last one may be lost.
    let sent = match reach(live, rt, &uid, true, true).await {
        Ok(r) => r.told && r.devices.contains(&device::MOBILE),
        Err(why) => {
            log::warn!("e2ee: session setup with this account's other devices: {why}");
            false
        }
    };
    if sent {
        let mut store = live.e2ee.store();
        if std::mem::take(&mut store.setup.ask_owed) {
            live.e2ee.save(&store);
        }
    }
    if let Ok(list) = fetch_list(rt).await {
        apply_list(live, list);
    }
    fetch_groups(live).await;
    // Its answer may have come while the list was read.
    if !live.e2ee.store().setup.awaiting_phone {
        SetupStep::Done
    } else if sent {
        SetupStep::WaitingForPhone
    } else {
        SetupStep::Failed(SetupProblem::Phone)
    }
}

/// The phone's session message (an init, or its answer to ours) was read.
pub(super) fn phone_answered<T: Transport + 'static>(live: &Live<T>) {
    let waited = {
        let mut store = live.e2ee.store();
        let waited = std::mem::take(&mut store.setup.awaiting_phone);
        if waited {
            live.e2ee.save(&store);
        }
        waited
    };
    if waited {
        log::info!("e2ee: the phone answered this computer's setup");
        live.e2ee.set_step(SetupStep::Done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registrations_are_spaced_and_counted_by_the_day() {
        let now = 10 * DAY_MS;
        assert_eq!(not_before(&[], now), None);
        assert_eq!(not_before(&[now - GAP_MS], now), None);
        assert_eq!(not_before(&[now - 1], now), Some(now - 1 + GAP_MS));
        let three = [now - 3 * GAP_MS, now - 2 * GAP_MS, now - GAP_MS];
        assert_eq!(not_before(&three, now), Some(now - 3 * GAP_MS + DAY_MS));
        assert_eq!(not_before(&[now - DAY_MS; 3], now), None);
        // Setting the clock back does not lift the limits.
        assert_eq!(not_before(&[now + DAY_MS], now), Some(now + GAP_MS));
        assert_eq!(not_before(&[now + DAY_MS; 3], now), Some(now + DAY_MS));
    }
}
