//! Which disappearing time a message goes with, also when the server's list cannot be had.
//!
//! The list (`getConvers`) is **unverified** against live Zalo, so nothing may depend on it
//! answering. A send waits for it, or for a change on its way, a few seconds at most
//! ([`wait`]), while it still counts as waiting; then [`poll`] says at once what it goes with.
//! One task reads the list, again after growing pauses while it fails ([`start`]), and every
//! waiting message shares that one read. Without it, what is known of the chat decides
//! ([`Ttls::decide`]).
//!
//! What the user chose for a chat whose time could not be told is kept ([`Ttls::choose`]),
//! also over a restart, until the list is read or something says the time changed.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio::time::Instant;
use zalo_client::Transport;
use zalor_model::{ClientEvent, ConvId, MessageBody, MsgId, VanishEvent};

use super::{Live, map};
use crate::real::files::Fence;
use crate::real::stores::outbox_store::{self as store, Choices};

/// The longest pause between two reads of a list that keeps failing.
const PAUSE_MAX: Duration = Duration::from_mins(5);

/// How long the choice to send without a limit stands, in milliseconds. It also ends with the
/// run (it is not written) and with anything that shows a timer in the chat.
const NO_LIMIT_STANDS_MS: i64 = 24 * 3_600_000;

/// How long the client waits, and pauses.
#[derive(Clone, Copy, Debug)]
pub struct Waits {
    /// The most one message waits for its chat's time, and one request is given.
    pub bound: Duration,
    /// The first pause after a failed read; it doubles.
    pub pause: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            bound: Duration::from_secs(5),
            pause: Duration::from_secs(2),
        }
    }
}

/// What a message goes with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::real) enum Time {
    /// Send: the chat's time is known, or the best sign of it was taken.
    Send,
    /// The signs disagree, or a change may or may not have been made: the user says whether
    /// this message goes with this time or without one.
    Ask(i64),
    /// The connection was lost while waiting: the message waits for it.
    Wait,
}

/// The ttl of each conversation, in milliseconds (absent: none), and how far it can be
/// trusted.
#[derive(Default)]
pub(in crate::real) struct Ttls {
    known: Mutex<Known>,
    pub(super) waits: Waits,
    /// Said when a change or a read ends.
    changed: watch::Sender<()>,
    /// Wakes the task that reads the list.
    wanted: Arc<Notify>,
    /// Held while a time is stored and told to the model, so both happen in one order.
    order: Mutex<()>,
    /// Where the user's choices are kept, when this process may write them.
    keep: Option<Keep>,
    /// What the chat cache of an earlier run says, read when first needed.
    stored: OnceLock<Signs>,
}

impl Drop for Ttls {
    /// Ends the reading task.
    fn drop(&mut self) {
        self.wanted.notify_one();
    }
}

struct Keep {
    root: PathBuf,
    uid: String,
    fence: Fence,
}

/// What the cache holds: the times of chats, and the time of each chat's newest text.
#[derive(Default)]
struct Signs {
    times: HashMap<ConvId, i64>,
    recent: HashMap<ConvId, (i64, i64)>,
}

#[derive(Default)]
struct Known {
    times: HashMap<ConvId, i64>,
    /// Whether the server's list has been read on this connection.
    listed: bool,
    /// Chats whose time was told on its own on this connection, and when.
    told: HashMap<ConvId, u64>,
    /// The wall clock of the newest list, and of each time told on its own.
    list_at: Option<i64>,
    told_at: HashMap<ConvId, i64>,
    /// The time (of the message, ttl) of each chat's newest text seen in this session.
    recent: HashMap<ConvId, (i64, i64)>,
    /// Changes on their way, by chat: how many, and the time the last one asked for.
    changing: HashMap<ConvId, (usize, i64)>,
    /// Changes with an unknown outcome: the time to offer, and when.
    unsure: HashMap<ConvId, (i64, u64)>,
    /// The time the user chose for a chat whose own could not be told, and when.
    chosen: Choices,
    /// Orders what was told against the lists asked for.
    step: u64,
    /// When the connection was last lost, and when the newest list that was taken was asked for.
    lost: u64,
    taken: u64,
    /// The task is reading (or pausing between reads), and its last read failed.
    reading: bool,
    failing: bool,
    /// Chats where the user was already told that the time could not be checked.
    said: HashSet<ConvId>,
}

impl Known {
    fn next(&mut self) -> u64 {
        self.step += 1;
        self.step
    }

    fn put(&mut self, conv: ConvId, ttl_ms: i64) {
        if ttl_ms > 0 {
            self.times.insert(conv, ttl_ms);
        } else {
            self.times.remove(&conv);
        }
    }

    /// The choice for `conv` that still stands.
    fn standing(&self, conv: &ConvId) -> Option<i64> {
        let &(ttl, at) = self.chosen.get(conv)?;
        let age = map::now().millis().saturating_sub(at);
        (ttl > 0 || (0..NO_LIMIT_STANDS_MS).contains(&age)).then_some(ttl)
    }

    fn time(&self, conv: &ConvId) -> i64 {
        self.times.get(conv).copied().unwrap_or(0)
    }

    /// The last time known of `conv` and when it was learnt: from this session, else from the
    /// cache (learnt before everything).
    fn last(&self, conv: &ConvId, stored: &Signs) -> Option<(i64, i64)> {
        match (self.told_at.get(conv), self.list_at) {
            (Some(&at), list) if list.is_none_or(|l| at >= l) => Some((self.time(conv), at)),
            (_, Some(at)) => Some((self.time(conv), at)),
            _ => stored.times.get(conv).map(|&t| (t, 0)),
        }
    }
}

impl Ttls {
    /// `chosen` as an earlier run kept it below `root`; without one, nothing is written.
    pub(in crate::real) fn new(
        waits: Waits,
        chosen: Choices,
        root: Option<PathBuf>,
        uid: &str,
        fence: Fence,
    ) -> Self {
        let mut ttls = Self::default();
        ttls.waits = waits;
        // One to send without a limit is of the run that made it.
        ttls.lock().chosen = chosen.into_iter().filter(|(_, c)| c.0 > 0).collect();
        ttls.keep = root.map(|root| Keep {
            root,
            uid: uid.to_owned(),
            fence,
        });
        ttls
    }

    /// Takes in the choices that were behind a lock at sign-in.
    pub(in crate::real) fn recover(&self) {
        let Some(keep) = &self.keep else {
            return;
        };
        let mut known = self.lock();
        let Some(sealed) = store::choices_behind(&keep.root, &keep.uid) else {
            return;
        };
        for (conv, choice) in sealed {
            known.chosen.entry(conv).or_insert(choice);
        }
        store::choices_seen(&keep.root, &keep.uid);
        self.persist(&known);
    }

    /// Writes the choices. Called with `known` locked, so writes keep their order.
    fn persist(&self, known: &Known) {
        if let Some(keep) = &self.keep {
            let lasting: Choices = known
                .chosen
                .iter()
                .filter(|(_, c)| c.0 > 0)
                .map(|(conv, c)| (conv.clone(), *c))
                .collect();
            keep.fence
                .write(|| store::save_choices(&keep.root, &keep.uid, &lasting));
        }
    }

    fn unchoose(&self, known: &mut Known, conv: &ConvId) {
        if known.chosen.remove(conv).is_some() {
            self.persist(known);
        }
    }

    /// The user said what a message of `conv` goes with: the next ones go so too.
    pub(in crate::real) fn choose(&self, conv: &ConvId, ttl_ms: i64) {
        let mut known = self.lock();
        known.unsure.remove(conv);
        known
            .chosen
            .insert(conv.clone(), (ttl_ms, map::now().millis()));
        self.persist(&known);
        drop(known);
        self.changed.send_replace(());
    }

    /// Whether a message of `conv` can go without asking or waiting: its time is known, or the
    /// user chose one.
    pub(in crate::real) fn is_settled(&self, conv: &ConvId) -> bool {
        let chose = {
            let known = self.lock();
            !known.changing.contains_key(conv) && known.standing(conv).is_some()
        };
        chose || self.is_known(conv)
    }

    /// Said when a time is told, read or changed.
    pub(in crate::real) fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn lock(&self) -> crate::lock_order::Ranked<MutexGuard<'_, Known>> {
        crate::lock_order::ranked(crate::lock_order::Rank::VanishTimes, || {
            self.known.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    pub(super) fn ordered(&self) -> crate::lock_order::Ranked<MutexGuard<'_, ()>> {
        crate::lock_order::ranked(crate::lock_order::Rank::VanishOrder, || {
            self.order.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    /// A time told on its own (our change, or a control).
    pub(super) fn set(&self, conv: &ConvId, ttl_ms: i64) {
        let mut known = self.lock();
        let step = known.next();
        known.told.insert(conv.clone(), step);
        known.told_at.insert(conv.clone(), map::now().millis());
        known.unsure.remove(conv);
        known.put(conv.clone(), ttl_ms);
        self.unchoose(&mut known, conv);
        drop(known);
        self.changed.send_replace(());
    }

    /// Whether `conv`'s time is known: the server's list has been read, or this conversation's
    /// was told since, and no change of it is on its way or in doubt.
    fn is_known(&self, conv: &ConvId) -> bool {
        let known = self.lock();
        !known.changing.contains_key(conv)
            && !known.unsure.contains_key(conv)
            && (known.listed || known.told.contains_key(conv))
    }

    fn is_changing(&self, conv: &ConvId) -> bool {
        self.lock().changing.contains_key(conv)
    }

    /// The connection was lost: what changes elsewhere from now on is not heard. The times are
    /// kept, but none counts as known.
    pub(in crate::real) fn forget(&self) {
        let mut known = self.lock();
        known.lost = known.next();
        known.listed = false;
        known.failing = false;
        known.told.clear();
    }

    /// Whether [`Self::forget`] was ever called.
    pub(in crate::real) fn was_forgotten(&self) -> bool {
        self.lock().lost > 0
    }

    pub(in crate::real) fn lost_at(&self) -> u64 {
        self.lock().lost
    }

    /// Asks the task for the list, unless it is at it.
    pub(in crate::real) fn want(&self) {
        let mut known = self.lock();
        if !known.reading {
            known.reading = true;
            self.wanted.notify_one();
        }
    }

    /// [`Self::want`], cutting a pause short.
    pub(super) fn want_now(&self) {
        self.lock().reading = true;
        self.wanted.notify_one();
    }

    /// To be taken before the list is asked for, and handed to [`Self::replace`].
    pub(super) fn asking(&self) -> u64 {
        self.lock().next()
    }

    /// Takes the server's list, which was asked for at `asked`. What was told since is newer
    /// than the list and stays. Returns the times as they are now, or `None` when the list is
    /// too old to be taken.
    pub(super) fn replace(
        &self,
        asked: u64,
        list: Vec<(ConvId, i64)>,
    ) -> Option<Vec<(ConvId, i64)>> {
        let mut known = self.lock();
        if asked < known.lost || asked < known.taken {
            return None;
        }
        known.taken = asked;
        known.listed = true;
        known.list_at = Some(map::now().millis());
        if !known.chosen.is_empty() {
            known.chosen.clear();
            self.persist(&known);
        }
        known.unsure.retain(|_, (_, at)| *at > asked);
        let newer: Vec<(ConvId, i64)> = known
            .told
            .iter()
            .filter(|(_, at)| **at > asked)
            .map(|(c, _)| (c.clone(), known.time(c)))
            .collect();
        known.times = list.into_iter().filter(|(_, t)| *t > 0).collect();
        for (conv, ttl) in newer {
            known.put(conv, ttl);
        }
        Some(known.times.iter().map(|(c, t)| (c.clone(), *t)).collect())
    }

    pub(super) fn begin_change(&self, conv: &ConvId, ttl_ms: i64) {
        let mut known = self.lock();
        let entry = known.changing.entry(conv.clone()).or_default();
        *entry = (entry.0 + 1, ttl_ms);
        self.unchoose(&mut known, conv);
    }

    pub(super) fn end_change(&self, conv: &ConvId) {
        let mut known = self.lock();
        if let Some(n) = known.changing.get_mut(conv) {
            n.0 -= 1;
            if n.0 == 0 {
                known.changing.remove(conv);
            }
        }
        drop(known);
        self.changed.send_replace(());
    }

    /// A change to `ttl_ms` got no answer: the server may or may not have it.
    pub(super) fn doubt(&self, conv: &ConvId, ttl_ms: i64) {
        let mut known = self.lock();
        let offer = if ttl_ms > 0 { ttl_ms } else { known.time(conv) };
        self.unchoose(&mut known, conv);
        if offer > 0 {
            let step = known.next();
            known.unsure.insert(conv.clone(), (offer, step));
        }
    }

    /// Takes note of the texts of an arriving event: whether the chat's newest one disappears.
    /// `ttl` says the time of a message (0 for none).
    pub(super) fn observe(&self, conv: &ConvId, ts: i64, body: &MessageBody, ttl: i64) {
        let text = matches!(body, MessageBody::Text(_) | MessageBody::RichText(_));
        let mut known = self.lock();
        // A newer text that says otherwise, or anything newer with a timer where the user chose
        // none: the time changed since the choice.
        if known.chosen.get(conv).is_some_and(|&(chosen, at)| {
            ts > at && ((text && chosen != ttl) || (chosen == 0 && ttl > 0))
        }) {
            self.unchoose(&mut known, conv);
        }
        if !text {
            return;
        }
        let newest = known.recent.entry(conv.clone()).or_insert((ts, ttl));
        if ts >= newest.0 {
            *newest = (ts, ttl);
        }
    }

    pub(super) fn get(&self, conv: &ConvId) -> i64 {
        self.lock().time(conv)
    }

    /// What `conv`'s next message goes with while the list cannot be had, and the time it then
    /// goes with (0 for none).
    fn decide(&self, conv: &ConvId, stored: &Signs) -> (Time, i64) {
        let mut known = self.lock();
        if let Some(&(_, asked)) = known.changing.get(conv) {
            let offer = if asked > 0 { asked } else { known.time(conv) };
            if offer > 0 {
                return (Time::Ask(offer), 0);
            }
        }
        if let Some(ttl) = known.standing(conv) {
            known.put(conv.clone(), ttl);
            return (Time::Send, ttl);
        }
        if let Some(&(offer, _)) = known.unsure.get(conv) {
            return (Time::Ask(offer), 0);
        }
        let last = known.last(conv, stored);
        let since = last.map_or(i64::MIN, |l| l.1);
        let recent = [known.recent.get(conv), stored.recent.get(conv)]
            .into_iter()
            .flatten()
            .max_by_key(|r| r.0)
            .filter(|r| r.0 > since)
            .map(|r| r.1);
        let time = match (last.map(|l| l.0), recent) {
            (Some(t), r) if t > 0 => {
                if r.is_some_and(|r| r != t) {
                    return (Time::Ask(t), 0);
                }
                t
            }
            // It was off, and a newer text disappears.
            (Some(_), Some(r)) if r > 0 => return (Time::Ask(r), 0),
            (None, Some(r)) => r,
            _ => 0,
        };
        known.put(conv.clone(), time);
        (Time::Send, time)
    }

    /// Whether the user is still to be told about `conv`.
    fn say_once(&self, conv: &ConvId) -> bool {
        self.lock().said.insert(conv.clone())
    }
}

/// Reads what the cache of this account says (blocking).
fn read_cache(folder: &std::path::Path) -> Signs {
    let Some(snapshot) = crate::cache::load(folder) else {
        return Signs::default();
    };
    let ttls: HashMap<&MsgId, i64> = snapshot
        .vanish
        .messages
        .iter()
        .map(|(id, ttl)| (id, *ttl))
        .collect();
    let recent = snapshot
        .messages
        .iter()
        .filter_map(|chat| {
            let newest = chat
                .messages
                .iter()
                .filter(|m| matches!(m.body, MessageBody::Text(_) | MessageBody::RichText(_)))
                .max_by_key(|m| m.ts.millis())?;
            let ttl = ttls.get(&newest.server_id).copied().unwrap_or(0);
            Some((chat.conv.clone(), (newest.ts.millis(), ttl)))
        })
        .collect();
    Signs {
        times: snapshot.vanish.conversations.into_iter().collect(),
        recent,
    }
}

async fn stored<T: Transport + 'static>(live: &Live<T>) -> &Signs {
    if live.vanish.stored.get().is_none() {
        let folder = live
            .sync_root
            .as_deref()
            .and_then(|root| crate::cache::path_for(root, &live.uid));
        let signs = match folder {
            Some(folder) => tokio::task::spawn_blocking(move || read_cache(&folder))
                .await
                .unwrap_or_default(),
            None => Signs::default(),
        };
        let _ = live.vanish.stored.set(signs);
    }
    live.vanish.stored.get_or_init(Signs::default)
}

/// Waits for what is on its way, a few seconds at most, or until the connection is lost.
pub(in crate::real) async fn wait<T: Transport + 'static>(live: &Live<T>, conv: &ConvId) {
    let deadline = Instant::now() + live.vanish.waits.bound;
    let lost = live.vanish.lost_at();
    let mut changes = live.vanish.changes();
    // Before anything else: [`poll`] needs it.
    stored(live).await;
    while live.vanish.lost_at() == lost && !live.vanish.is_settled(conv) {
        if !live.vanish.is_changing(conv) {
            if live.vanish.lock().failing {
                break;
            }
            live.vanish.want();
        }
        if !matches!(
            tokio::time::timeout_at(deadline, changes.changed()).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
}

/// What the next message of `conv` goes with, at once ([`Live::ttl_of`] then has the time), and
/// what to tell the model about it. `None`: [`wait`] first. `waited`: it has, so what is known
/// decides.
pub(in crate::real) fn poll<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    waited: bool,
) -> Option<(Time, Option<ClientEvent>)> {
    let ttls = &live.vanish;
    if ttls.is_known(conv) {
        return Some((Time::Send, None));
    }
    let decides =
        waited || ttls.is_settled(conv) || (!ttls.is_changing(conv) && ttls.lock().failing);
    if !decides {
        return None;
    }
    let stored = ttls.stored.get()?;
    let (time, ttl) = ttls.decide(conv, stored);
    let notice = (time == Time::Send && ttls.say_once(conv)).then(|| {
        ClientEvent::Vanish(VanishEvent::Unchecked {
            conv: conv.clone(),
            ttl_ms: ttl,
        })
    });
    Some((time, notice))
}

/// [`wait`] and [`poll`] in one, for what is written without the queue.
pub(in crate::real) async fn ensure<T: Transport + 'static>(live: &Live<T>, conv: &ConvId) -> Time {
    let lost = live.vanish.lost_at();
    wait(live, conv).await;
    if live.vanish.lost_at() != lost {
        return Time::Wait;
    }
    let Some((time, notice)) = poll(live, conv, true) else {
        return Time::Wait;
    };
    if let Some(notice) = notice {
        live.emit(notice);
    }
    time
}

/// The task that reads the list when it is wanted, one per sign-in.
pub(in crate::real) fn start<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let weak: Weak<Live<T>> = Arc::downgrade(live);
    let wanted = live.vanish.wanted.clone();
    tokio::spawn(async move {
        loop {
            wanted.notified().await;
            let mut pause = None;
            loop {
                let Some(live) = weak.upgrade() else {
                    return;
                };
                let got = super::read(&live).await;
                let next = pause.map_or(live.vanish.waits.pause, |p: Duration| {
                    (p * 2).min(PAUSE_MAX)
                });
                {
                    let mut known = live.vanish.lock();
                    known.failing = got == super::Read::Failed;
                    known.reading = got != super::Read::Taken;
                }
                live.vanish.changed.send_replace(());
                drop(live);
                match got {
                    super::Read::Taken => break,
                    // Asked before the connection was lost: ask again at once.
                    super::Read::Stale => {}
                    super::Read::Failed => {
                        pause = Some(next);
                        tokio::select! {
                            () = tokio::time::sleep(next) => {}
                            () = wanted.notified() => pause = None,
                        }
                    }
                }
            }
        }
    });
}

/// Waits, a few seconds at most, for one read of the list.
pub(super) async fn refresh<T: Transport + 'static>(live: &Live<T>) {
    let mut changes = live.vanish.changed.subscribe();
    live.vanish.want_now();
    let _ = tokio::time::timeout(live.vanish.waits.bound, changes.changed()).await;
}

#[cfg(test)]
mod choice_tests {
    use super::*;

    fn chose(ttl: i64) -> (Ttls, ConvId) {
        let ttls = Ttls::default();
        let conv = ConvId::new("u:3");
        ttls.choose(&conv, ttl);
        (ttls, conv)
    }

    fn age(ttls: &Ttls, conv: &ConvId, by: i64) {
        if let Some(choice) = ttls.lock().chosen.get_mut(conv) {
            choice.1 -= by;
        }
    }

    #[test]
    fn no_limit_stands_for_a_day_and_a_time_for_as_long_as_nothing_says_otherwise() {
        for (ttl, stands) in [(0, false), (3_600_000, true)] {
            let (ttls, conv) = chose(ttl);
            age(&ttls, &conv, NO_LIMIT_STANDS_MS - 60_000);
            assert!(ttls.is_settled(&conv), "{ttl}");
            age(&ttls, &conv, 120_000);
            assert_eq!(ttls.is_settled(&conv), stands, "{ttl}");
        }
    }

    #[test]
    fn anything_newer_with_a_timer_ends_the_choice_of_no_limit() {
        let photo = MessageBody::Unsupported {
            msg_type: "chat.photo".into(),
        };
        let (ttls, conv) = chose(0);
        let now = map::now().millis();
        // Older than the choice, or without a timer: nothing new.
        ttls.observe(&conv, now - 60_000, &photo, 1000);
        ttls.observe(&conv, now + 60_000, &photo, 0);
        assert!(ttls.is_settled(&conv));
        ttls.observe(&conv, now + 60_000, &photo, 1000);
        assert!(!ttls.is_settled(&conv));
    }
}
