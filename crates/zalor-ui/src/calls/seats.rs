//! Who has a tile in a group call too big to show everybody. A member keeps their seat: tiles
//! do not jump. Somebody hidden who speaks takes the seat of the one who spoke longest ago;
//! a pinned member keeps the first.

use std::collections::HashMap;

use egui::Vec2;
use zalor_model::{CallMember, CallMemberState, UserId};

/// A tile is at least this big; a smaller screen shows fewer people.
const MIN_TILE: Vec2 = Vec2::new(130.0, 76.0);
/// Tiles at most, ours included: no more pictures than this are decoded.
const MOST: usize = 16;

/// Who a tile is of: the media id, and the account for those who have none yet.
pub(crate) type Seat = (u32, Option<UserId>);

pub(crate) fn seat_of(m: &CallMember) -> Seat {
    (m.uid, (m.uid == 0).then(|| m.user.clone()).flatten())
}

/// How many tiles of a readable size `area` holds, ours included.
pub(crate) fn capacity(area: Vec2, gap: f32) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a handful of tiles"
    )]
    let fit = |room: f32, tile: f32| ((room + gap) / (tile + gap)).max(1.0) as usize;
    (fit(area.x, MIN_TILE.x) * fit(area.y, MIN_TILE.y)).clamp(2, MOST)
}

#[derive(Default)]
pub(crate) struct Seats {
    shown: Vec<Seat>,
    pub pinned: Option<Seat>,
    /// When each was last heard, by the count of arrangements.
    heard: HashMap<Seat, u64>,
    turn: u64,
}

/// Who is preferred for a free seat: seen before heard, heard before waited for.
fn rank(m: &CallMember) -> u8 {
    match m.state {
        CallMemberState::InCall if m.camera_on => 0,
        CallMemberState::InCall => 1,
        CallMemberState::Calling | CallMemberState::Ringing => 2,
        _ => 3,
    }
}

impl Seats {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Seats at most `room` of `members`; `focus` counts as speaking. Gives them in the order of
    /// their tiles.
    pub(crate) fn arrange<'a>(
        &mut self,
        members: &[&'a CallMember],
        room: usize,
        focus: Option<u32>,
    ) -> Vec<&'a CallMember> {
        self.turn += 1;
        let here: HashMap<Seat, &CallMember> = members.iter().map(|m| (seat_of(m), *m)).collect();
        let speaking =
            |m: &CallMember| m.speaking || (focus.is_some_and(|f| f == m.uid) && m.uid != 0);
        for m in members.iter().filter(|m| speaking(m)) {
            self.heard.insert(seat_of(m), self.turn);
        }
        self.heard.retain(|k, _| here.contains_key(k));
        self.shown.retain(|k| here.contains_key(k));
        self.pinned = self.pinned.take().filter(|k| here.contains_key(k));
        // Fewer seats than before: those silent longest give theirs up.
        while self.shown.len() > room {
            let Some(i) = self.quietest(&here, |_| true) else {
                break;
            };
            self.shown.remove(i);
        }
        let mut waiting: Vec<&CallMember> = members
            .iter()
            .copied()
            .filter(|m| !self.shown.contains(&seat_of(m)))
            .collect();
        waiting.sort_by_key(|m| (!speaking(m), rank(m)));
        for m in waiting {
            if self.shown.len() < room {
                self.shown.push(seat_of(m));
            } else if speaking(m)
                && let Some(i) = self.quietest(&here, |other| !speaking(other))
            {
                self.shown[i] = seat_of(m);
            }
        }
        if let Some(pin) = self.pinned.clone()
            && room > 0
        {
            match self.shown.iter().position(|k| *k == pin) {
                Some(i) => {
                    let k = self.shown.remove(i);
                    self.shown.insert(0, k);
                }
                None => {
                    self.shown.truncate(room - 1);
                    self.shown.insert(0, pin);
                }
            }
        }
        self.shown
            .iter()
            .filter_map(|k| here.get(k).copied())
            .collect()
    }

    /// The seat of the one heard longest ago who may give it up; never the pinned one.
    fn quietest(
        &self,
        here: &HashMap<Seat, &CallMember>,
        may: impl Fn(&CallMember) -> bool,
    ) -> Option<usize> {
        self.shown
            .iter()
            .enumerate()
            .filter(|(_, k)| self.pinned.as_ref() != Some(*k))
            .filter(|(_, k)| here.get(*k).is_some_and(|m| may(m)))
            // Of equals, the last one.
            .min_by_key(|(i, k)| (self.heard.get(*k).copied().unwrap_or(0), usize::MAX - i))
            .map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(uid: u32) -> CallMember {
        CallMember {
            uid,
            user: None,
            name: uid.to_string(),
            avatar_url: None,
            state: CallMemberState::InCall,
            muted: false,
            camera_on: true,
            speaking: false,
        }
    }

    fn uids(list: &[&CallMember]) -> Vec<u32> {
        list.iter().map(|m| m.uid).collect()
    }

    fn arrange(seats: &mut Seats, all: &[CallMember], room: usize) -> Vec<u32> {
        uids(&seats.arrange(&all.iter().collect::<Vec<_>>(), room, None))
    }

    #[test]
    fn seats_are_kept_and_a_speaker_takes_the_quietest() {
        let mut all: Vec<CallMember> = (1..=50).map(member).collect();
        let mut seats = Seats::default();
        assert_eq!(arrange(&mut seats, &all, 4), [1, 2, 3, 4]);
        all[1].speaking = true;
        assert_eq!(arrange(&mut seats, &all, 4), [1, 2, 3, 4], "no jumping");
        all[1].speaking = false;
        all[29].speaking = true;
        assert_eq!(arrange(&mut seats, &all, 4), [1, 2, 3, 30]);
        all[29].speaking = false;
        all[39].speaking = true;
        // 2 and 30 spoke lately; 3 is the last of those who did not.
        assert_eq!(arrange(&mut seats, &all, 4), [1, 2, 40, 30]);
        // Somebody leaves: the others stay, the next fills the end.
        all.remove(0);
        assert_eq!(arrange(&mut seats, &all, 4), [2, 40, 30, 3]);
    }

    #[test]
    fn a_pinned_member_stays_first() {
        let mut all: Vec<CallMember> = (1..=20).map(member).collect();
        let mut seats = Seats::default();
        arrange(&mut seats, &all, 3);
        seats.pinned = Some((17, None));
        assert_eq!(arrange(&mut seats, &all, 3), [17, 1, 2]);
        for i in [4, 5, 6] {
            all[i].speaking = true;
        }
        assert_eq!(arrange(&mut seats, &all, 3)[0], 17);
        // A smaller window keeps the pinned one.
        assert_eq!(arrange(&mut seats, &all, 1), [17]);
    }

    #[test]
    fn a_small_screen_shows_fewer_and_never_more_than_the_limit() {
        assert_eq!(capacity(Vec2::new(296.0, 420.0), 8.0), 10);
        assert_eq!(capacity(Vec2::new(1200.0, 640.0), 8.0), MOST);
        assert_eq!(capacity(Vec2::new(100.0, 60.0), 8.0), 2);
    }
}
