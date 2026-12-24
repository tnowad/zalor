//! Tidying the friend list, on this device: friends there was no chat with for a long time,
//! friends who share a phone number, and vCards in and out.

use std::collections::BTreeMap;

use super::vcard::Card;
use crate::domain::Profile;
use crate::ids::{Timestamp, UserId};
use crate::state::State;

/// A friend without a message for this long counts as quiet.
pub const QUIET_AFTER_DAYS: i64 = 180;

/// A phone number in one spelling (`84…`), to compare by; `None` for text that is too short.
pub fn phone_key(phone: &str) -> Option<String> {
    let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
    // "00" before a country code says the same as "+".
    let digits = digits.strip_prefix("00").unwrap_or(&digits);
    let digits = match digits.strip_prefix('0') {
        Some(rest) => format!("84{rest}"),
        None => digits.to_owned(),
    };
    (digits.len() >= 9).then_some(digits)
}

/// What [`State::import_cards`] did.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Imported {
    /// Cards whose number belongs to a friend.
    pub friends: usize,
    /// Notes taken from those cards.
    pub notes: usize,
    /// Name and number of the cards that match no friend.
    pub others: Vec<(String, String)>,
}

zalo_redact::redacted_debug!(struct Imported { friends, notes });

impl State {
    /// The friends the tidying pages and the export cover: those on the friend list, and
    /// nobody whose chat is hidden behind the PIN. Empty until that list has been read.
    fn listed_friends(&self) -> Vec<&Profile> {
        let Some(friends) = self.contacts().friends() else {
            return Vec::new();
        };
        let mut list: Vec<&Profile> = self
            .profiles()
            .filter(|p| friends.contains(&p.user_id))
            .filter(|p| !self.is_hidden(&crate::direct_conv_id(&p.user_id)))
            .collect();
        list.sort_by(|a, b| {
            a.display_name
                .cmp(&b.display_name)
                .then_with(|| a.user_id.as_str().cmp(b.user_id.as_str()))
        });
        list
    }

    /// Friends whose newest message known here is older than [`QUIET_AFTER_DAYS`], with its
    /// time, oldest first. A friend with no message here is not listed: the history on this
    /// device may be short or missing, which says nothing about them.
    pub fn quiet_friends(&self, now: Timestamp) -> Vec<(&Profile, Timestamp)> {
        let limit = now.millis() - QUIET_AFTER_DAYS * 86_400_000;
        let mut list: Vec<(&Profile, Timestamp)> = self
            .listed_friends()
            .into_iter()
            .filter_map(|p| {
                let c = self.conversation(&crate::direct_conv_id(&p.user_id))?;
                c.last_message.as_ref()?;
                let last = c.last_activity;
                (last.millis() > 0 && last.millis() < limit).then_some((p, last))
            })
            .collect();
        list.sort_by_key(|(_, last)| last.millis());
        list
    }

    /// Friends who share a phone number: each number with two or more of them.
    pub fn duplicate_phones(&self) -> Vec<(String, Vec<&Profile>)> {
        let mut by_phone: BTreeMap<String, Vec<&Profile>> = BTreeMap::new();
        for p in self.listed_friends() {
            if let Some(key) = self.contacts().phone(&p.user_id).and_then(phone_key) {
                by_phone.entry(key).or_default().push(p);
            }
        }
        by_phone.retain(|_, list| list.len() > 1);
        by_phone.into_iter().collect()
    }

    /// The friends as vCards, with the notes kept here.
    pub fn export_cards(&self) -> Vec<Card> {
        self.listed_friends()
            .into_iter()
            .map(|p| Card {
                name: p.display_name.clone(),
                phones: self
                    .contacts()
                    .phone(&p.user_id)
                    .map(str::to_owned)
                    .into_iter()
                    .collect(),
                birthday: self.contacts().birthday(&p.user_id),
                note: self
                    .organizer()
                    .note(&p.user_id)
                    .unwrap_or_default()
                    .to_owned(),
            })
            .collect()
    }

    /// Takes the notes of cards whose number belongs to a friend (a note already here stays),
    /// and lists the numbers that belong to nobody. Zalo is not asked and nobody is added.
    pub fn import_cards(&mut self, cards: &[Card]) -> Imported {
        let mut friends: BTreeMap<String, UserId> = BTreeMap::new();
        for p in self.listed_friends() {
            if let Some(key) = self.contacts().phone(&p.user_id).and_then(phone_key) {
                friends.insert(key, p.user_id.clone());
            }
        }
        let mut done = Imported::default();
        for card in cards {
            let found = card
                .phones
                .iter()
                .filter_map(|p| phone_key(p))
                .find_map(|k| friends.get(&k));
            if let Some(user) = found {
                done.friends += 1;
                if !card.note.is_empty()
                    && self.organizer().note(user).is_none()
                    && self.organize(|o| o.set_note(user, &card.note))
                {
                    done.notes += 1;
                }
            } else if let Some(phone) = card.phones.iter().find(|p| phone_key(p).is_some()) {
                done.others.push((card.name.clone(), phone.clone()));
            }
        }
        done
    }
}

#[cfg(test)]
#[path = "tidy_tests.rs"]
mod tests;
