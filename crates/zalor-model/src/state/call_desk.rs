//! What the running call has beyond [`crate::Call`], all of it on this computer only: how loud
//! each person is played, push to talk, who is speaking, the "you are muted" warning, a screen
//! share paused for privacy, and the notes written about calls.

use super::State;
use crate::call::{CallCommand, CallNote, MAX_CALL_NOTE, MAX_CALL_NOTES, MAX_PEER_VOLUME};
use crate::event::Command;

/// The running call's own switches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // independent switches and states of one call
pub struct CallDesk {
    call_id: u32,
    /// Nobody is played here.
    pub deafened: bool,
    /// Percent per member (media UID; 0 is the peer of a 1-1 call), where not 100.
    volumes: Vec<(u32, u16)>,
    /// While muted, holding the talk key or button sends our voice.
    pub push_to_talk: bool,
    /// The talk key or button is held.
    pub talking: bool,
    /// The peer of a 1-1 call is speaking.
    pub peer_speaking: bool,
    /// We seem to talk while muted.
    pub talking_muted: bool,
    /// The screen share sends nothing: something private is on screen.
    pub share_paused: bool,
    /// Our video is not sent: the network only carries the sound.
    pub video_held: bool,
    /// Nothing has come from anyone for long.
    pub silent: bool,
    /// A pulled headset would go unnoticed here.
    pub output_unwatched: bool,
    /// Our camera stopped during the call.
    pub camera_lost: bool,
    /// The speaker or headset went away: nothing is played.
    pub output_lost: bool,
    pub figures: Option<crate::call::CallFigures>,
}

impl CallDesk {
    /// How loud `uid` is played, in percent.
    pub fn volume(&self, uid: u32) -> u16 {
        self.volumes
            .iter()
            .find(|v| v.0 == uid)
            .map_or(100, |v| v.1)
    }
}

impl State {
    /// The running call's switches; all off for a new call.
    pub fn call_desk(&self) -> CallDesk {
        let id = self.call().and_then(|c| c.call_id);
        id.filter(|id| *id == self.desk.call_id)
            .map(|_| self.desk.clone())
            .unwrap_or_default()
    }

    /// The desk of the running call, to change it.
    pub(crate) fn desk_mut(&mut self) -> Option<&mut CallDesk> {
        let id = self.call().and_then(|c| c.call_id)?;
        if self.desk.call_id != id {
            self.desk = CallDesk {
                call_id: id,
                ..CallDesk::default()
            };
        }
        Some(&mut self.desk)
    }

    /// The desk, when `call_id` is the running call.
    pub(crate) fn desk_of(&mut self, call_id: u32) -> Option<&mut CallDesk> {
        self.call().filter(|c| c.call_id == Some(call_id))?;
        self.desk_mut()
    }

    /// Plays nobody here (or everyone again). The others are not told.
    pub fn set_call_deafened(&mut self, on: bool) -> Option<Command> {
        self.desk_mut()?.deafened = on;
        Some(Command::Call(CallCommand::Deafen { on }))
    }

    /// Plays `uid` (0: the peer of a 1-1 call) at `percent` here.
    pub fn set_call_volume(&mut self, uid: u32, percent: u16) -> Option<Command> {
        let percent = percent.min(MAX_PEER_VOLUME);
        let desk = self.desk_mut()?;
        if desk.volume(uid) == percent {
            return None;
        }
        desk.volumes.retain(|v| v.0 != uid);
        if percent != 100 {
            desk.volumes.push((uid, percent));
        }
        Some(Command::Call(CallCommand::Volume { uid, percent }))
    }

    /// Turns push to talk on (muting, as it starts from silence) or off.
    pub fn set_push_to_talk(&mut self, on: bool) -> Vec<Command> {
        let Some(desk) = self.desk_mut() else {
            return Vec::new();
        };
        desk.push_to_talk = on;
        let mut commands = Vec::new();
        commands.extend(self.set_talking(false));
        if on && self.call().is_some_and(|c| !c.muted) {
            commands.extend(self.set_call_muted(true));
        }
        commands
    }

    /// The talk key or button went down or up. Only while muted with push to talk on; the
    /// others still see us as muted, as nothing is signalled.
    pub fn set_talking(&mut self, on: bool) -> Option<Command> {
        let muted = self.call().is_some_and(|c| c.muted);
        let desk = self.desk_mut()?;
        let on = on && desk.push_to_talk && muted;
        if desk.talking == on {
            return None;
        }
        desk.talking = on;
        desk.talking_muted = false;
        Some(Command::Call(CallCommand::Talk { on }))
    }

    /// Says again that the talk key is still held: the client mutes by itself otherwise.
    pub fn keep_talking(&mut self) -> Option<Command> {
        self.call_desk()
            .talking
            .then_some(Command::Call(CallCommand::Talk { on: true }))
    }

    /// Plays again on whatever speaker there is now.
    pub fn resume_sound(&mut self) -> Option<Command> {
        let desk = self.desk_mut()?;
        std::mem::take(&mut desk.output_lost).then_some(Command::Call(CallCommand::ResumeSound))
    }

    /// Closes the "you are muted" warning.
    pub fn dismiss_talking_muted(&mut self) {
        if let Some(desk) = self.desk_mut() {
            desk.talking_muted = false;
        }
    }

    /// Stops the screen share's picture going out, or lets it again.
    pub fn set_share_paused(&mut self, on: bool) -> Option<Command> {
        let desk = self.desk_mut()?;
        if desk.share_paused == on {
            return None;
        }
        desk.share_paused = on;
        Some(Command::Call(CallCommand::PauseShare { on }))
    }

    /// The notes about past calls, newest first. Those of hidden chats are left out.
    pub fn call_notes(&self) -> impl Iterator<Item = &CallNote> {
        self.notes.iter().filter(|n| !self.is_hidden(&n.conv))
    }

    /// The note of one call, by its conversation and start.
    pub fn call_note(&self, conv: &crate::ids::ConvId, started: i64) -> &str {
        self.notes
            .iter()
            .find(|n| n.conv == *conv && n.started == started)
            .map_or("", |n| n.text.as_str())
    }

    /// Writes (or, with an empty text, removes) a call's note. Kept on this computer only.
    pub fn save_call_note(&mut self, mut note: CallNote) -> Option<Command> {
        self.account()?;
        if note.text.chars().count() > MAX_CALL_NOTE {
            note.text = note.text.chars().take(MAX_CALL_NOTE).collect();
        }
        let old = self
            .notes
            .iter()
            .position(|n| n.conv == note.conv && n.started == note.started);
        if note.text.trim().is_empty() {
            self.notes.remove(old?);
        } else if let Some(i) = old {
            if self.notes[i] == note {
                return None;
            }
            self.notes[i] = note;
        } else {
            self.notes.push(note);
            self.notes.sort_by_key(|n| std::cmp::Reverse(n.started));
            self.notes.truncate(MAX_CALL_NOTES);
        }
        Some(Command::Call(CallCommand::SaveNotes(self.notes.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Account;
    use crate::call::OngoingGroupCall;
    use crate::ids::{ConvId, UserId};

    #[test]
    fn a_call_rejoined_starts_with_a_fresh_desk() {
        let mut s = State::default();
        s.apply(crate::ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.ongoing_calls.push(OngoingGroupCall {
            call_id: 9,
            conv: ConvId::new("g:1"),
            title: "G".into(),
            video: false,
            in_call: 1,
        });
        assert!(s.join_group_call(9, false).is_some());
        assert!(s.set_call_deafened(true).is_some());
        assert!(s.set_share_paused(true).is_some());
        s.call = None;
        assert!(s.join_group_call(9, false).is_some());
        assert_eq!(s.call_desk(), CallDesk::default());
        assert!(
            s.set_share_paused(true).is_some(),
            "the driver is told again"
        );
    }
}
