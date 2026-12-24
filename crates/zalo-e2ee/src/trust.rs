//! What this device remembers to notice a change of trust (`docs/re/e2ee.md` §13): the
//! identity key of each device of each peer (trust on first use) and the notices not yet
//! acknowledged. Kept in the sealed store, and bounded.
//!
//! Chats are named by the caller's ids; the store does not interpret them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Peers whose keys are kept; the least recently seen is forgotten first.
pub const MAX_PEERS: usize = 5000;
/// Devices kept per peer (Zalo has three slots: phone, Web, PC).
pub const MAX_DEVICES: usize = 8;
/// Chats with a notice.
pub const MAX_CHATS: usize = 5000;
/// People named by one chat's notice.
pub const MAX_NOTICE_USERS: usize = 32;

/// What changed about a person's keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyChange {
    /// A known device now has another identity key.
    Changed,
    /// A device appeared next to the known ones.
    NewDevice,
}

/// What a chat still has to tell the user.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Encryption was turned off and the user has not yet agreed to send without it.
    #[serde(default)]
    pub off: bool,
    /// People whose key on a known device changed.
    #[serde(default)]
    pub changed: BTreeSet<String>,
    /// People with a new device.
    #[serde(default)]
    pub added: BTreeSet<String>,
}

impl Notice {
    pub fn is_empty(&self) -> bool {
        !self.off && self.changed.is_empty() && self.added.is_empty()
    }

    fn add(&mut self, uid: &str, change: KeyChange) {
        match change {
            KeyChange::Changed => {
                self.added.remove(uid);
                if self.changed.len() < MAX_NOTICE_USERS {
                    self.changed.insert(uid.to_owned());
                }
            }
            KeyChange::NewDevice => {
                if !self.changed.contains(uid) && self.added.len() < MAX_NOTICE_USERS {
                    self.added.insert(uid.to_owned());
                }
            }
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct PeerKeys {
    /// Identity public key (base64) by device id.
    devices: BTreeMap<u32, String>,
    /// The server's full device list was seen: a device not in `devices` is a new one.
    #[serde(default)]
    listed: bool,
    /// A counter of the last sighting, for eviction.
    #[serde(default)]
    seen: u64,
}

/// The persisted trust state.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Trust {
    /// The store was written before this existed ([`Self::before`]).
    #[serde(skip)]
    pub(crate) legacy: bool,
    #[serde(default)]
    keys: BTreeMap<String, PeerKeys>,
    /// Changes noticed and not yet put into a chat's notice.
    #[serde(default)]
    pending: BTreeMap<String, KeyChange>,
    #[serde(default)]
    notices: BTreeMap<String, Notice>,
    /// The identity key the phone signed the last message sync with.
    #[serde(default)]
    sync_sender: Option<String>,
    #[serde(default)]
    clock: u64,
}

zalo_redact::redacted_debug!(
    struct Trust {}
);

impl Trust {
    /// What a store without this field reads as: its sessions seed it.
    pub(crate) fn before() -> Self {
        Self {
            legacy: true,
            ..Self::default()
        }
    }

    fn peer(&mut self, uid: &str) -> &mut PeerKeys {
        if !self.keys.contains_key(uid) && self.keys.len() >= MAX_PEERS {
            let oldest = self
                .keys
                .iter()
                .min_by_key(|(_, p)| p.seen)
                .map(|(u, _)| u.clone());
            if let Some(u) = oldest {
                self.keys.remove(&u);
            }
        }
        self.clock += 1;
        let peer = self.keys.entry(uid.to_owned()).or_default();
        peer.seen = self.clock;
        peer
    }

    /// Remembers the identity key `uid`'s `device` showed. Returns what changed; the first
    /// key seen is trusted silently.
    pub fn observe(&mut self, uid: &str, device: u32, identity: &[u8]) -> Option<KeyChange> {
        let key = crate::b64::encode(identity);
        let peer = self.peer(uid);
        let change = match peer.devices.get(&device) {
            Some(known) if *known == key => return None,
            Some(_) => Some(KeyChange::Changed),
            None if peer.devices.len() >= MAX_DEVICES => return None,
            None => (peer.listed && !peer.devices.is_empty()).then_some(KeyChange::NewDevice),
        };
        peer.devices.insert(device, key);
        // Bounded like the chats it will be told in.
        if let Some(c) = change
            && (self.pending.len() < MAX_CHATS || self.pending.contains_key(uid))
        {
            let entry = self.pending.entry(uid.to_owned()).or_insert(c);
            if c == KeyChange::Changed {
                *entry = c;
            }
        }
        change
    }

    /// Every device the server listed for `uid` (541 with all devices).
    pub fn observe_list<K: AsRef<[u8]>>(
        &mut self,
        uid: &str,
        devices: impl IntoIterator<Item = (u32, K)>,
    ) {
        let mut any = false;
        for (device, identity) in devices {
            self.observe(uid, device, identity.as_ref());
            any = true;
        }
        if any {
            self.peer(uid).listed = true;
        }
    }

    /// Whether `identity` is the remembered key of one of `uid`'s devices.
    pub fn knows(&self, uid: &str, identity: &[u8]) -> bool {
        let key = crate::b64::encode(identity);
        self.keys
            .get(uid)
            .is_some_and(|p| p.devices.values().any(|k| *k == key))
    }

    /// The key the phone signed a message sync with. Returns whether it differs from the one of
    /// the last sync and is not an encryption key known for this account (`own`).
    pub fn observe_sync_sender(&mut self, own: &str, identity: &[u8]) -> bool {
        let key = crate::b64::encode(identity);
        let changed = self.sync_sender.as_ref().is_some_and(|k| *k != key);
        self.sync_sender = Some(key);
        changed && !self.knows(own, identity)
    }

    /// Puts pending changes into chats' notices. `chat` is where they were noticed, with the
    /// people it concerns (`members`; our own devices, `own`, concern every chat). A peer's
    /// change also goes to the 1-1 chat `one_to_one` names for them. Returns the chats whose
    /// notice changed; what concerns no chat yet stays pending.
    pub fn deliver(
        &mut self,
        own: &str,
        chat: Option<&str>,
        members: &[String],
        one_to_one: impl Fn(&str) -> Option<String>,
    ) -> BTreeSet<String> {
        let mut touched = BTreeSet::new();
        let mut done = Vec::new();
        for (uid, change) in &self.pending {
            let mut chats = BTreeSet::new();
            if let Some(chat) = chat
                && (uid == own || members.contains(uid))
            {
                chats.insert(chat.to_owned());
            }
            if uid != own {
                chats.extend(one_to_one(uid));
            }
            if chats.is_empty() {
                continue;
            }
            done.push(uid.clone());
            for c in chats {
                if self.notices.contains_key(&c) || self.notices.len() < MAX_CHATS {
                    self.notices.entry(c.clone()).or_default().add(uid, *change);
                    touched.insert(c);
                }
            }
        }
        for uid in done {
            self.pending.remove(&uid);
        }
        touched
    }

    /// The chats with something to tell.
    pub fn notices(&self) -> impl Iterator<Item = (&str, &Notice)> {
        self.notices.iter().map(|(c, n)| (c.as_str(), n))
    }

    pub fn notice(&self, chat: &str) -> Notice {
        self.notices.get(chat).cloned().unwrap_or_default()
    }

    /// Encryption was turned off for `chat`. Returns whether that is news.
    pub fn set_off(&mut self, chat: &str) -> bool {
        if !self.notices.contains_key(chat) && self.notices.len() >= MAX_CHATS {
            // Room is made at the cost of a key notice, never of holding back a send.
            let victim = self
                .notices
                .iter()
                .find(|(_, n)| !n.off)
                .map(|(c, _)| c.clone());
            if let Some(c) = victim {
                self.notices.remove(&c);
            }
        }
        !std::mem::replace(
            &mut self.notices.entry(chat.to_owned()).or_default().off,
            true,
        )
    }

    /// Whether sends to `chat` wait for the user to agree to send without encryption.
    pub fn is_off(&self, chat: &str) -> bool {
        self.notices.get(chat).is_some_and(|n| n.off)
    }

    /// Encryption is on again. Returns whether the notice changed.
    pub fn clear_off(&mut self, chat: &str) -> bool {
        let Some(n) = self.notices.get_mut(chat) else {
            return false;
        };
        let was = std::mem::replace(&mut n.off, false);
        if n.is_empty() {
            self.notices.remove(chat);
        }
        was
    }

    /// The user read the chat's notice. `saw_off`: it said encryption was off, and they accept
    /// sending without it; a notice they closed before that arrived keeps holding sends.
    pub fn acknowledge(&mut self, chat: &str, saw_off: bool) {
        let off = !saw_off && self.is_off(chat);
        self.notices.remove(chat);
        if off {
            self.set_off(chat);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(
        clippy::unnecessary_wraps,
        reason = "stands for a lookup that may find nothing"
    )]
    fn one(uid: &str) -> Option<String> {
        Some(format!("u:{uid}"))
    }

    #[test]
    fn first_use_is_silent_and_a_change_is_one_notice() {
        let mut t = Trust::default();
        assert_eq!(t.observe("p", 0, b"a"), None);
        // Learnt one message at a time before the full list: still silent.
        assert_eq!(t.observe("p", 2, b"b"), None);
        t.observe_list("p", [(0, &b"a"[..]), (2, b"b")]);
        assert!(t.deliver("me", None, &[], one).is_empty());
        assert_eq!(t.observe("p", 0, b"a2"), Some(KeyChange::Changed));
        assert_eq!(t.observe("p", 0, b"a2"), None);
        assert_eq!(
            t.deliver("me", None, &[], one),
            BTreeSet::from(["u:p".to_owned()])
        );
        assert_eq!(t.notice("u:p").changed, BTreeSet::from(["p".to_owned()]));
        assert!(t.deliver("me", None, &[], one).is_empty());
        t.acknowledge("u:p", false);
        assert!(t.notice("u:p").is_empty());
    }

    #[test]
    fn a_device_added_after_the_list_is_noticed() {
        let mut t = Trust::default();
        t.observe_list("p", [(0, &b"a"[..])]);
        assert_eq!(t.observe("p", 1, b"w"), Some(KeyChange::NewDevice));
        t.deliver("me", None, &[], one);
        assert_eq!(t.notice("u:p").added, BTreeSet::from(["p".to_owned()]));
        // A change outranks it.
        t.observe("p", 0, b"z");
        t.deliver("me", None, &[], one);
        let n = t.notice("u:p");
        assert!(n.added.is_empty() && n.changed.contains("p"));
    }

    #[test]
    fn a_group_gets_one_notice_and_own_devices_wait_for_a_chat() {
        let mut t = Trust::default();
        for u in ["a", "b", "me"] {
            t.observe_list(u, [(0, &b"1"[..])]);
            t.observe(u, 0, b"2");
        }
        let none = |_: &str| None;
        assert!(t.deliver("me", None, &[], none).is_empty());
        let touched = t.deliver("me", Some("g:1"), &["a".into(), "b".into()], none);
        assert_eq!(touched, BTreeSet::from(["g:1".to_owned()]));
        assert_eq!(t.notice("g:1").changed.len(), 3);
    }

    #[test]
    fn turning_off_holds_until_acknowledged_or_back_on() {
        let mut t = Trust::default();
        assert!(t.set_off("u:p"));
        assert!(!t.set_off("u:p"));
        assert!(t.is_off("u:p"));
        assert!(t.clear_off("u:p"));
        assert!(!t.is_off("u:p"));
        t.set_off("u:p");
        t.acknowledge("u:p", false);
        assert!(t.is_off("u:p"), "what was not shown is not agreed to");
        t.acknowledge("u:p", true);
        assert!(!t.is_off("u:p"));
    }

    #[test]
    fn it_is_bounded() {
        let mut t = Trust::default();
        for i in 0..MAX_PEERS + 10 {
            t.observe(&i.to_string(), 0, b"k");
        }
        assert_eq!(t.keys.len(), MAX_PEERS);
        assert!(!t.keys.contains_key("0"), "the least recently seen went");
        for d in 0..20 {
            t.observe("x", d, b"k");
        }
        assert_eq!(t.keys["x"].devices.len(), MAX_DEVICES);
        for i in 0..MAX_CHATS + 5 {
            t.set_off(&format!("u:{i}"));
        }
        // A held send is never forgotten to keep the bound.
        assert_eq!(t.notices.len(), MAX_CHATS + 5);
    }

    #[test]
    fn a_device_that_leaves_and_returns_is_silent_with_the_same_key() {
        let mut t = Trust::default();
        t.observe_list("p", [(0, &b"a"[..]), (1, b"w")]);
        t.observe_list("p", [(0, &b"a"[..])]);
        assert_eq!(t.observe("p", 1, b"w"), None);
        t.observe_list("p", [(0, &b"a"[..])]);
        assert_eq!(t.observe("p", 1, b"w2"), Some(KeyChange::Changed));
    }

    #[test]
    fn migration_and_dismissal_survive_a_restart() {
        let mut t = Trust::default();
        t.observe_list("p", [(0, &b"a"[..])]);
        t.observe("p", 0, b"b");
        t.deliver("me", None, &[], one);
        t.acknowledge("u:p", false);
        let t2: Trust = serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
        assert!(t2.notice("u:p").is_empty());
        let mut t2 = t2;
        assert_eq!(t2.observe("p", 0, b"b"), None);
    }

    #[test]
    fn sync_sender_is_compared_with_the_last_sync_and_known_keys() {
        let mut t = Trust::default();
        assert!(!t.observe_sync_sender("me", b"s1"));
        assert!(!t.observe_sync_sender("me", b"s1"));
        assert!(t.observe_sync_sender("me", b"s2"));
        t.observe("me", 0, b"phone");
        assert!(!t.observe_sync_sender("me", b"phone"));
    }
}
