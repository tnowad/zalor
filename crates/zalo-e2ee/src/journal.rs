//! Plaintexts of envelopes decrypted but perhaps not yet saved by their reader.
//!
//! Decrypting moves the ratchet, so the same envelope cannot be decrypted twice.
//! A client that can be given it again (the realtime queues, after a restart)
//! keeps the plaintext here, in the same file and the same write as the ratchet
//! state, until the message itself is saved.

use sha2::{Digest, Sha256};

use crate::store::E2eeStore;

/// Entries kept at most; the oldest go first. Far above what a client has
/// received and not yet saved.
const MAX_ENTRIES: usize = 16_384;

/// The name of `envelope` in the journal.
pub fn envelope_id(envelope: &str) -> String {
    crate::b64::encode(&Sha256::digest(envelope.as_bytes()))
}

impl E2eeStore {
    /// The plaintext [`Self::keep_plaintext`] stored for `envelope`.
    pub fn kept_plaintext(&self, envelope: &str) -> Option<Vec<u8>> {
        self.journal
            .get(&envelope_id(envelope))
            .and_then(|(_, plain)| crate::b64::decode(plain))
    }

    /// Keeps the plaintext of `envelope` until [`Self::forget_plaintexts`].
    pub fn keep_plaintext(&mut self, envelope: &str, plain: &[u8]) {
        while self.journal.len() >= MAX_ENTRIES {
            let oldest = self
                .journal
                .iter()
                .min_by_key(|(_, (order, _))| *order)
                .map(|(id, _)| id.clone());
            let Some(oldest) = oldest else { break };
            self.journal.remove(&oldest);
        }
        let order = self
            .journal
            .values()
            .map(|(order, _)| order + 1)
            .max()
            .unwrap_or(0);
        self.journal
            .insert(envelope_id(envelope), (order, crate::b64::encode(plain)));
    }

    /// Drops every entry; whether there were any.
    pub fn clear_plaintexts(&mut self) -> bool {
        let any = !self.journal.is_empty();
        self.journal.clear();
        any
    }

    /// Drops the entries named by [`envelope_id`]; whether there were any.
    pub fn forget_plaintexts(&mut self, ids: &[String]) -> bool {
        let before = self.journal.len();
        for id in ids {
            self.journal.remove(id);
        }
        self.journal.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_until_forgotten_and_saved_with_the_store() {
        let mut store = E2eeStore::default();
        store.keep_plaintext("env", b"hello");
        let json = serde_json::to_string(&store).unwrap();
        let mut store: E2eeStore = serde_json::from_str(&json).unwrap();
        assert_eq!(store.kept_plaintext("env").as_deref(), Some(&b"hello"[..]));
        assert_eq!(store.kept_plaintext("other"), None);
        assert!(store.forget_plaintexts(&[envelope_id("env")]));
        assert_eq!(store.kept_plaintext("env"), None);
        assert!(!store.forget_plaintexts(&[envelope_id("env")]));
    }
}
