//! App lock (the official client's "Zalo Lock" passcode): the stored credential and the
//! wrong-attempt lockout.
//!
//! The original keeps a four-character passcode in its "pin vault" (module `pin-vault` in
//! `app/main-dist/main.js`): a random 16-byte salt and `PBKDF2-HMAC-SHA256` with 210000
//! iterations (`Gr=21e4` @1379913, `$r` @1379790), compared in constant time (`qr`), never the
//! passcode itself. The lockout (`Tr`, `vr`, the `verify` body @1396900): the sixth wrong
//! attempt locks for `multiplier * lockout_base_ms` (the default base is 180000 ms, `S/Yx`
//! @9666860 in `compact-app-pc`); once a lock expires the attempt count restarts and the
//! multiplier grows by one; a correct passcode resets both. The original keeps the lockout in
//! memory only (`lockout_persist` defaults to 0), so a restart forgets it. zalor keeps it on disk
//! ([`Kept`]), and therefore bounds the wait ([`MAX_MULTIPLIER`]).
//!
//! Everything here is pure: the caller passes the salt and the clock.

use std::collections::BTreeMap;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// The passcode is exactly this many characters (`minLength`/`maxLength` 4 in both the dialog and
/// the lock screen; `4===this.passCode.length` enables the button).
pub const PASSCODE_LEN: usize = 4;
/// Wrong attempts before a lockout (`r>=6` in `verify`).
pub const MAX_ATTEMPTS: u32 = 6;
/// The first lockout lasts this long (`lockout_base_ms` default, 3 minutes); the n-th lasts n
/// times as long.
pub const LOCKOUT_BASE_MS: i64 = 180_000;
/// The longest lockout is this many times [`LOCKOUT_BASE_MS`] (30 minutes): a kept count must
/// never lock anybody out for good.
pub const MAX_MULTIPLIER: u32 = 10;
/// PBKDF2 iterations of a new credential.
pub const ITERATIONS: u32 = 210_000;
/// Salt length in bytes.
pub const SALT_LEN: usize = 16;

/// A stored passcode: salt, iteration count and the derived key, hex. Never the passcode.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub salt: String,
    pub iterations: u32,
    pub hash: String,
}

zalo_redact::redacted_debug!(struct LockEntry { iterations });

/// The owner of the entry that stands for a lock that was set and can no longer be read (a
/// damaged file): it holds for every account, no passcode opens it, and signing out removes it.
pub const UNKNOWN_OWNER: &str = "*";

/// The credentials, by account id (the vault's entries are scoped by user id).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LockStore(pub BTreeMap<String, LockEntry>);

impl std::fmt::Debug for LockStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LockStore(..)")
    }
}

impl LockStore {
    /// The lock of `user`: its own, else the one of [`UNKNOWN_OWNER`].
    pub fn get(&self, user: &str) -> Option<&LockEntry> {
        self.0.get(user).or_else(|| self.0.get(UNKNOWN_OWNER))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn set(&mut self, user: &str, entry: LockEntry) {
        self.0.insert(user.to_owned(), entry);
    }

    /// Removes the lock of `user` on signing out or with the passcode, and with it the
    /// unreadable one.
    pub fn remove(&mut self, user: &str) -> bool {
        let unknown = self.0.remove(UNKNOWN_OWNER).is_some();
        self.0.remove(user).is_some() || unknown
    }
}

/// Whether `text` is a well-formed passcode (four characters).
pub fn is_well_formed(text: &str) -> bool {
    text.chars().count() == PASSCODE_LEN
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// `PBKDF2-HMAC-SHA256(password, salt, iterations)`, one 32-byte block.
fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let Ok(base) = Hmac::<Sha256>::new_from_slice(password) else {
        // HMAC takes keys of any length.
        return [0; 32];
    };
    let mut mac = base.clone();
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    let mut u: [u8; 32] = mac.finalize().into_bytes().into();
    let mut out = u;
    for _ in 1..iterations.max(1) {
        let mut mac = base.clone();
        mac.update(&u);
        u = mac.finalize().into_bytes().into();
        for (o, x) in out.iter_mut().zip(u) {
            *o ^= x;
        }
    }
    out
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl LockEntry {
    /// Stores `passcode` under `salt` (random bytes from the caller).
    pub fn new(passcode: &str, salt: [u8; SALT_LEN]) -> Self {
        Self::with_iterations(passcode, salt, ITERATIONS)
    }

    /// Like [`Self::new`] with another iteration count (tests use few).
    pub fn with_iterations(passcode: &str, salt: [u8; SALT_LEN], iterations: u32) -> Self {
        Self {
            salt: hex(&salt),
            iterations,
            hash: hex(&pbkdf2(passcode.as_bytes(), &salt, iterations)),
        }
    }

    /// An entry no passcode matches, for a lock that cannot be read.
    pub fn unreadable() -> Self {
        Self {
            salt: String::new(),
            iterations: 1,
            hash: String::new(),
        }
    }

    /// Whether any passcode could match. An entry read from a damaged file may hold none.
    pub fn can_be_checked(&self) -> bool {
        unhex(&self.salt).is_some() && unhex(&self.hash).is_some_and(|h| h.len() == 32)
    }

    /// Whether `passcode` matches. A damaged entry never matches.
    pub fn matches(&self, passcode: &str) -> bool {
        let (Some(salt), Some(want)) = (unhex(&self.salt), unhex(&self.hash)) else {
            return false;
        };
        same(&pbkdf2(passcode.as_bytes(), &salt, self.iterations), &want)
    }
}

/// What of a [`Lockout`] is written down. The wait is the time still to run, not a time of day,
/// so that setting the clock changes nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub attempts: u32,
    pub multiplier: u32,
    pub wait_ms: u64,
}

/// The wrong-attempt counter. The times it is given are those of a monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lockout {
    attempts: u32,
    locked_until_ms: Option<i64>,
    multiplier: u32,
}

impl Default for Lockout {
    fn default() -> Self {
        Self {
            attempts: 0,
            locked_until_ms: None,
            multiplier: 1,
        }
    }
}

/// What a check of the passcode came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Wrong; further attempts are allowed.
    Wrong,
    /// Too many tries (or still locked): nothing is accepted until `until_ms`.
    Locked {
        until_ms: i64,
        multiplier: u32,
    },
}

impl Lockout {
    /// A lock that ran out starts over: no attempts, a longer next lock (`Tr`).
    fn expire(&mut self, now_ms: i64) {
        if let Some(until) = self.locked_until_ms
            && now_ms >= until
        {
            *self = Self {
                attempts: 0,
                locked_until_ms: None,
                multiplier: (self.multiplier + 1).min(MAX_MULTIPLIER),
            };
        }
    }

    /// When the lock ends, if it is locked at `now_ms` (`getLockoutState`).
    pub fn locked_until(&mut self, now_ms: i64) -> Option<i64> {
        self.expire(now_ms);
        self.locked_until_ms.filter(|&until| now_ms < until)
    }

    /// The multiplier of the current or next lock (1, 2, 3, ...).
    pub fn multiplier(&self) -> u32 {
        self.multiplier
    }

    /// What to write down at `now_ms`.
    pub fn kept(&mut self, now_ms: i64) -> Kept {
        self.expire(now_ms);
        let wait = self.locked_until_ms.map_or(0, |until| until - now_ms);
        Kept {
            attempts: self.attempts,
            multiplier: self.multiplier,
            wait_ms: u64::try_from(wait).unwrap_or(0),
        }
    }

    /// The counter that was written down, at `now_ms`: what was left of a wait starts to run
    /// again. Values out of range are brought into it.
    pub fn restore(kept: Kept, now_ms: i64) -> Self {
        let multiplier = kept.multiplier.clamp(1, MAX_MULTIPLIER);
        let longest = i64::from(MAX_MULTIPLIER) * LOCKOUT_BASE_MS;
        let wait = i64::try_from(kept.wait_ms).map_or(longest, |w| w.min(longest));
        let most = if wait > 0 {
            MAX_ATTEMPTS
        } else {
            MAX_ATTEMPTS - 1
        };
        Self {
            attempts: kept.attempts.min(most),
            locked_until_ms: (wait > 0).then(|| now_ms.saturating_add(wait)),
            multiplier,
        }
    }

    /// A first wait with no tries counted before it: for a record that cannot be read.
    pub fn waiting(now_ms: i64) -> Self {
        Self {
            attempts: MAX_ATTEMPTS,
            locked_until_ms: Some(now_ms.saturating_add(LOCKOUT_BASE_MS)),
            multiplier: 1,
        }
    }

    /// Counts a try before the passcode is compared (and sets the lock at the sixth).
    ///
    /// # Errors
    ///
    /// The [`Verdict::Locked`] that holds: nothing may be tried, and nothing was counted.
    pub fn begin(&mut self, now_ms: i64) -> Result<(), Verdict> {
        if let Some(until_ms) = self.locked_until(now_ms) {
            return Err(Verdict::Locked {
                until_ms,
                multiplier: self.multiplier,
            });
        }
        self.attempts += 1;
        if self.attempts >= MAX_ATTEMPTS {
            self.locked_until_ms = Some(now_ms + i64::from(self.multiplier) * LOCKOUT_BASE_MS);
        }
        Ok(())
    }

    /// What the try counted by [`Self::begin`] came to: a match clears everything, so a correct
    /// sixth try still opens.
    pub fn settle(&mut self, matched: bool) -> Verdict {
        if matched {
            *self = Self::default();
            return Verdict::Ok;
        }
        match self.locked_until_ms {
            Some(until_ms) => Verdict::Locked {
                until_ms,
                multiplier: self.multiplier,
            },
            None => Verdict::Wrong,
        }
    }

    /// Checks `passcode` against `entry` at `now_ms`, counting the attempt as `verify` does.
    pub fn verify(&mut self, entry: &LockEntry, passcode: &str, now_ms: i64) -> Verdict {
        match self.begin(now_ms) {
            Ok(()) => self.settle(is_well_formed(passcode) && entry.matches(passcode)),
            Err(locked) => locked,
        }
    }
}

/// Seconds left until `until_ms`, rounded up, as the lock screen's countdown shows (`Math.ceil`).
pub fn remaining_secs(until_ms: i64, now_ms: i64) -> u64 {
    let left = (until_ms - now_ms).max(0);
    u64::try_from(left / 1000 + i64::from(left % 1000 > 0)).unwrap_or(0)
}

/// The lock screen's countdown, `HH : MM : SS` (`app-lock__main__timer`).
pub fn countdown_hms(secs: u64) -> String {
    format!(
        "{:02} : {:02} : {:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The dialog's countdown, `MM:SS` (`JL7D` @7212826): minutes are not wrapped at the hour.
pub fn countdown_ms(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: [u8; SALT_LEN] = [7; SALT_LEN];

    fn entry(pin: &str) -> LockEntry {
        // Few iterations keep the test quick; the algorithm is the same.
        LockEntry::with_iterations(pin, SALT, 50)
    }

    #[test]
    fn pbkdf2_matches_known_vectors() {
        // RFC 7914 §11: PBKDF2-HMAC-SHA256("passwd", "salt", 1, 64) begins 55ac046e56e3089f...
        let key = pbkdf2(b"passwd", b"salt", 1);
        assert_eq!(
            hex(&key),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"
        );
        // ... and ("Password", "NaCl", 80000) begins 4ddcd8f60b98be21830cee5ef22701f9.
        let key = pbkdf2(b"Password", b"NaCl", 80_000);
        assert!(hex(&key).starts_with("4ddcd8f60b98be21830cee5ef22701f9"));
    }

    #[test]
    fn the_passcode_is_not_stored() {
        let e = entry("1234");
        assert!(!e.hash.contains("1234") && !e.salt.contains("1234"));
        let json = serde_json::to_string(&e).expect("serializes");
        assert!(!json.contains("1234"));
        assert!(e.matches("1234"));
        assert!(!e.matches("1235"));
        assert!(!e.matches(""));
        // Another salt gives another hash.
        let other = LockEntry::with_iterations("1234", [8; SALT_LEN], 50);
        assert_ne!(e.hash, other.hash);
    }

    #[test]
    fn a_damaged_entry_never_matches() {
        let mut e = entry("1234");
        e.hash = "zz".into();
        assert!(!e.matches("1234"));
        e.hash.clear();
        assert!(!e.matches("1234"));
    }

    #[test]
    fn an_unreadable_lock_holds_for_everyone_until_a_sign_out() {
        let mut store = LockStore::default();
        store.set(UNKNOWN_OWNER, LockEntry::unreadable());
        store.set("1", entry("1234"));
        assert!(store.get("1").is_some_and(|e| e.matches("1234")));
        assert!(store.get("2").is_some_and(|e| !e.matches("")));
        assert!(store.get("2").is_some_and(|e| !e.can_be_checked()));
        assert!(store.get("1").is_some_and(LockEntry::can_be_checked));
        assert!(store.remove("2"));
        assert_eq!(store.get("2"), None);
        assert!(store.get("1").is_some());
    }

    #[test]
    fn well_formed_means_four_characters() {
        assert!(is_well_formed("1234") && is_well_formed("ab\u{e9}!"));
        assert!(!is_well_formed("123") && !is_well_formed("12345") && !is_well_formed(""));
    }

    #[test]
    fn the_sixth_wrong_try_locks_for_three_minutes() {
        let e = entry("1234");
        let mut l = Lockout::default();
        for _ in 0..5 {
            assert_eq!(l.verify(&e, "0000", 1_000), Verdict::Wrong);
        }
        assert_eq!(
            l.verify(&e, "0000", 1_000),
            Verdict::Locked {
                until_ms: 1_000 + 180_000,
                multiplier: 1
            }
        );
        // While locked even the right passcode is refused, and nothing is counted.
        assert_eq!(
            l.verify(&e, "1234", 100_000),
            Verdict::Locked {
                until_ms: 181_000,
                multiplier: 1
            }
        );
        // After it ends the count restarts and the next lock will be twice as long.
        assert_eq!(l.verify(&e, "0000", 181_000), Verdict::Wrong);
        assert_eq!(l.multiplier(), 2);
        for _ in 0..4 {
            assert_eq!(l.verify(&e, "0000", 182_000), Verdict::Wrong);
        }
        assert_eq!(
            l.verify(&e, "0000", 182_000),
            Verdict::Locked {
                until_ms: 182_000 + 360_000,
                multiplier: 2
            }
        );
    }

    #[test]
    fn a_kept_counter_keeps_the_tries_and_the_wait_and_never_locks_for_good() {
        let e = entry("1234");
        let mut l = Lockout::default();
        for _ in 0..3 {
            l.verify(&e, "0000", 0);
        }
        let mut back = Lockout::restore(l.kept(0), 500);
        assert_eq!(back, l);
        for _ in 0..3 {
            back.verify(&e, "0000", 500);
        }
        // Half of the wait ran; a later process, whose clock starts anywhere, runs the rest.
        let kept = back.kept(90_500);
        assert_eq!(kept.wait_ms, 90_000);
        let mut back = Lockout::restore(kept, 7);
        assert_eq!(back.locked_until(90_006), Some(90_007));
        assert_eq!(back.locked_until(90_007), None);
        let wild = Kept {
            attempts: u32::MAX,
            multiplier: u32::MAX,
            wait_ms: u64::MAX,
        };
        let longest = i64::from(MAX_MULTIPLIER) * LOCKOUT_BASE_MS;
        let mut back = Lockout::restore(wild, 0);
        assert_eq!(back.locked_until(0), Some(longest));
        assert_eq!(back.locked_until(longest), None);
        assert_eq!(back.multiplier(), MAX_MULTIPLIER);
    }

    #[test]
    fn a_correct_sixth_try_opens_and_resets_everything() {
        let e = entry("1234");
        let mut l = Lockout::default();
        for _ in 0..5 {
            l.verify(&e, "9999", 0);
        }
        assert_eq!(l.verify(&e, "1234", 0), Verdict::Ok);
        assert_eq!(l, Lockout::default());
        assert_eq!(l.verify(&e, "9999", 0), Verdict::Wrong);
    }

    #[test]
    fn a_malformed_try_counts_as_wrong() {
        let e = entry("1234");
        let mut l = Lockout::default();
        assert_eq!(l.verify(&e, "12", 0), Verdict::Wrong);
        assert_eq!(l.verify(&e, "123456", 0), Verdict::Wrong);
    }

    #[test]
    fn the_store_round_trips_as_json() {
        let mut store = LockStore::default();
        store.set("42", entry("1234"));
        let json = serde_json::to_string(&store).expect("serializes");
        let back: LockStore = serde_json::from_str(&json).expect("parses");
        assert_eq!(back, store);
        assert!(back.get("42").is_some_and(|e| e.matches("1234")));
        assert!(back.get("43").is_none());
    }

    #[test]
    fn countdowns() {
        assert_eq!(remaining_secs(10_500, 10_000), 1);
        assert_eq!(remaining_secs(11_000, 10_000), 1);
        assert_eq!(remaining_secs(10_000, 11_000), 0);
        assert_eq!(countdown_hms(180), "00 : 03 : 00");
        assert_eq!(countdown_hms(3_725), "01 : 02 : 05");
        assert_eq!(countdown_ms(180), "03:00");
        assert_eq!(countdown_ms(3_725), "62:05");
    }
}
