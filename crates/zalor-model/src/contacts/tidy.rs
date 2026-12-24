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
    let digits = match digits.strip_prefix('0') {
        Some(rest) => format!("84{rest}"),
        None => digits,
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
    /// The friends the tidying pages and the export cover: not the account, and nobody whose
    /// chat is hidden behind the PIN.
    fn listed_friends(&self) -> Vec<&Profile> {
        let me = self.account().map(|a| &a.user_id);
        let mut list: Vec<&Profile> = self
            .profiles()
            .filter(|p| Some(&p.user_id) != me)
            .filter(|p| !self.is_hidden(&crate::direct_conv_id(&p.user_id)))
            .collect();
        list.sort_by(|a, b| {
            a.display_name
                .cmp(&b.display_name)
                .then_with(|| a.user_id.as_str().cmp(b.user_id.as_str()))
        });
        list
    }

    /// Friends without a message in the last [`QUIET_AFTER_DAYS`], with the time of the last
    /// one where this device knows it. Never-chatted friends come first, then the oldest.
    pub fn quiet_friends(&self, now: Timestamp) -> Vec<(&Profile, Option<Timestamp>)> {
        let limit = now.millis() - QUIET_AFTER_DAYS * 86_400_000;
        let mut list: Vec<(&Profile, Option<Timestamp>)> = self
            .listed_friends()
            .into_iter()
            .filter_map(|p| {
                let last = self
                    .conversation(&crate::direct_conv_id(&p.user_id))
                    .map(|c| c.last_activity)
                    .filter(|t| t.millis() > 0);
                last.is_none_or(|t| t.millis() < limit).then_some((p, last))
            })
            .collect();
        list.sort_by_key(|(_, last)| last.map_or(0, Timestamp::millis));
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
