//! One-to-one calls: starting, answering, ending and their lines in the chat.

use super::State;
use crate::domain::{
    Call, CallOutcome, CallPhase, CallRecord, ConversationKind, DeliveryStatus, Message,
    MessageBody,
};
use crate::event::{ClientEvent, Command};
use crate::ids::{ConvId, Timestamp, UserId};
use crate::reactions::Reactions;

impl State {
    /// Calls the peer of the 1-1 conversation `conv`. `None` when signed out, `conv` is not a
    /// 1-1 chat, or a call is already running.
    pub fn start_call(&mut self, conv: &ConvId) -> Option<Command> {
        self.begin_call(conv, false)
    }

    /// A video call to the peer of the 1-1 conversation `conv`, camera on. `None` as for
    /// [`Self::start_call`].
    pub fn start_video_call(&mut self, conv: &ConvId) -> Option<Command> {
        self.begin_call(conv, true)
    }

    pub(super) fn begin_call(&mut self, conv: &ConvId, video: bool) -> Option<Command> {
        self.account()?;
        if self.call.is_some() {
            return None;
        }
        let c = self.conversations.get(conv)?;
        let ConversationKind::Direct { peer } = &c.kind else {
            return self.start_group_call(conv, video);
        };
        let peer = peer.clone();
        let peer_name = c.name.clone();
        self.desk = super::CallDesk::default();
        self.call = Some(Call {
            call_id: None,
            conv: conv.clone(),
            peer: peer.clone(),
            peer_name,
            outgoing: true,
            video,
            phase: CallPhase::Dialing,
            connected_at: None,
            muted: false,
            peer_muted: false,
            camera_on: video,
            peer_camera_on: video,
            held: false,
            peer_held: false,
            link: crate::call::CallLink::default(),
            sharing: false,
            group: None,
        });
        Some(Command::StartCall {
            conv: conv.clone(),
            peer,
            video,
        })
    }

    /// Picks up the ringing incoming call.
    pub fn answer_call(&mut self) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase == CallPhase::Incoming)?;
        call.phase = CallPhase::Connecting;
        Some(Command::AnswerCall)
    }

    /// Declines the ringing incoming call. The call stays (as ending) until the client reports
    /// its end.
    pub fn decline_call(&mut self) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase == CallPhase::Incoming)?;
        call.phase = CallPhase::Ending;
        Some(Command::DeclineCall)
    }

    /// Hangs up (or cancels, or declines) the running call.
    pub fn hang_up(&mut self) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase != CallPhase::Ending)?;
        let incoming = call.phase == CallPhase::Incoming;
        call.phase = CallPhase::Ending;
        Some(if incoming {
            Command::DeclineCall
        } else {
            Command::HangUpCall
        })
    }

    /// Mutes or unmutes our microphone in the running call.
    pub fn set_call_muted(&mut self, muted: bool) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase != CallPhase::Ending)?;
        call.muted = muted;
        if !muted && let Some(desk) = self.desk_mut() {
            desk.talking_muted = false;
            desk.talking = false;
        }
        Some(Command::SetCallMuted { muted })
    }

    /// Turns our camera on or off in the running video call (also before answering it).
    pub fn set_call_camera(&mut self, on: bool) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.video && c.phase != CallPhase::Ending)?;
        call.camera_on = on;
        Some(Command::SetCallCamera { on })
    }

    /// The call events of [`Self::apply`].
    pub(super) fn apply_call(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::CallStarted {
                call_id,
                conv,
                peer,
                video,
            } => self.call_started(call_id, conv, peer, video),
            ClientEvent::CallIncoming {
                call_id,
                conv,
                peer,
                peer_name,
                video,
            } => self.call_incoming(call_id, conv, peer, peer_name, video),
            ClientEvent::CallPhase { call_id, phase, at } => {
                if let Some(c) = self.call_mut(call_id)
                    && c.phase != CallPhase::Ending
                {
                    c.phase = phase;
                    if phase == CallPhase::Connected {
                        c.connected_at.get_or_insert(at);
                    }
                }
            }
            ClientEvent::CallPeerMuted { call_id, muted } => {
                if let Some(c) = self.call_mut(call_id) {
                    c.peer_muted = muted;
                }
            }
            ClientEvent::CallPeerCamera { call_id, on } => {
                if let Some(c) = self.call_mut(call_id) {
                    c.peer_camera_on = on;
                }
            }
            ClientEvent::CallEnded {
                call_id,
                conv,
                peer,
                outgoing,
                video,
                outcome,
                duration_s,
                ts,
            } => {
                let record = CallRecord {
                    outgoing,
                    video,
                    outcome,
                    duration_s,
                };
                self.call_ended(call_id, &conv, peer, record, ts);
            }
            _ => {}
        }
    }

    // ---- call events -------------------------------------------------------------------------

    /// The running call if it is `call_id`'s.
    pub(super) fn call_mut(&mut self, call_id: u32) -> Option<&mut Call> {
        self.call.as_mut().filter(|c| c.call_id == Some(call_id))
    }

    pub(super) fn call_started(&mut self, call_id: u32, conv: ConvId, peer: UserId, video: bool) {
        match &mut self.call {
            Some(c) if c.call_id.is_none() && c.outgoing && c.peer == peer => {
                c.call_id = Some(call_id);
                c.video = video;
            }
            Some(_) => {}
            None => {
                let peer_name = self.display_name(&peer).to_owned();
                self.desk = super::CallDesk::default();
                self.call = Some(Call {
                    call_id: Some(call_id),
                    conv,
                    peer,
                    peer_name,
                    outgoing: true,
                    video,
                    phase: CallPhase::Dialing,
                    connected_at: None,
                    muted: false,
                    peer_muted: false,
                    camera_on: video,
                    peer_camera_on: video,
                    held: false,
                    peer_held: false,
                    link: crate::call::CallLink::default(),
                    sharing: false,
                    group: None,
                });
            }
        }
    }

    pub(super) fn call_incoming(
        &mut self,
        call_id: u32,
        conv: ConvId,
        peer: UserId,
        peer_name: String,
        video: bool,
    ) {
        if self.call.is_some() || self.account().is_none() {
            return;
        }
        let known = self
            .profiles
            .get(&peer)
            .map(|p| p.display_name.clone())
            .or_else(|| self.conversations.get(&conv).map(|c| c.name.clone()));
        let peer_name = match known {
            Some(n) => n,
            None if !peer_name.is_empty() => peer_name,
            None => peer.as_str().to_owned(),
        };
        self.desk = super::CallDesk::default();
        self.call = Some(Call {
            call_id: Some(call_id),
            conv,
            peer,
            peer_name,
            outgoing: false,
            video,
            phase: CallPhase::Incoming,
            connected_at: None,
            muted: false,
            peer_muted: false,
            camera_on: video,
            peer_camera_on: video,
            held: false,
            peer_held: false,
            link: crate::call::CallLink::default(),
            sharing: false,
            group: None,
        });
    }

    pub(super) fn call_ended(
        &mut self,
        call_id: Option<u32>,
        conv: &ConvId,
        peer: UserId,
        record: CallRecord,
        ts: Timestamp,
    ) {
        let ours = self.call.as_ref().is_some_and(|c| match call_id {
            // Before our call has its id, only an end of the same direction can be its own.
            Some(id) => c
                .call_id
                .map_or(c.outgoing == record.outgoing, |own| own == id),
            None => c.call_id.is_none(),
        });
        if ours {
            self.member_outcomes = self.call.as_ref().and_then(nobody_joined);
            self.call = None;
            // Not for group calls (no single peer).
            self.redial = (record.outgoing
                && !peer.as_str().is_empty()
                && matches!(record.outcome, CallOutcome::NoAnswer | CallOutcome::Busy))
            .then(|| crate::call::Redial {
                conv: conv.clone(),
                video: record.video,
                weak_network: false,
            });
        }
        if self.account().is_none() {
            return;
        }
        if !self.conversations.contains_key(conv) {
            // A group call (no peer) of a group we do not know leaves no line.
            if peer.as_str().is_empty() {
                return;
            }
            self.insert_placeholder(conv, &peer);
        }
        let me = self.my_id().cloned().unwrap_or_else(|| peer.clone());
        let outgoing = record.outgoing;
        // The server's log of this call may be there already (it arrives while the call
        // winds down): then it is the line.
        if self
            .windows
            .get(conv)
            .is_some_and(|w| w.call_line_near(outgoing, ts, true).is_some())
        {
            return;
        }
        let missed = record.outcome == CallOutcome::Missed;
        let uid = self.next_uid();
        let message = Message {
            uid,
            local_id: None,
            server_id: None,
            sender: if outgoing { me } else { peer },
            outgoing,
            ts,
            body: MessageBody::Call(record),
            status: DeliveryStatus::Sent,
            reactions: Reactions::default(),
            rev: 0,
        };
        self.touch_preview(conv, &message);
        if missed
            && !self.reading(conv)
            && let Some(c) = self.conversations.get_mut(conv)
        {
            c.unread += 1;
            c.rev += 1;
        }
        self.windows
            .entry(conv.clone())
            .or_default()
            .insert(message);
        self.prune_window(conv);
    }
}

/// The outcomes of a group call we made that nobody joined.
fn nobody_joined(call: &Call) -> Option<crate::call::MemberOutcomes> {
    use crate::call::CallMemberState as S;
    let group = call.group.as_ref().filter(|_| call.outgoing)?;
    let mut members = Vec::new();
    for m in &group.members {
        match m.state {
            S::InCall | S::Left => return None,
            S::Failed(why) => members.push((m.name.clone(), why)),
            S::Calling | S::Ringing => {}
        }
    }
    (!members.is_empty()).then(|| crate::call::MemberOutcomes {
        conv: call.conv.clone(),
        members,
    })
}

/// The most entries [`State::call_log`] lists.
pub const CALL_LOG_LIMIT: usize = 200;

/// One call of the history: its chat, when, and what became of it.
#[derive(Clone, PartialEq, Eq)]
pub struct CallLogEntry {
    pub conv: ConvId,
    pub ts: Timestamp,
    pub record: CallRecord,
}

zalo_redact::redacted_debug!(struct CallLogEntry { conv, ts });

impl State {
    /// The calls in the loaded chats, newest first: the call lines, so it is kept, cleared at
    /// sign-out and covered by a chat's deletion as they are. Hidden chats are left out.
    pub fn call_log(&self) -> Vec<CallLogEntry> {
        let entry = |conv: &ConvId, m: &crate::domain::Message| match &m.body {
            MessageBody::Call(record) => Some(CallLogEntry {
                conv: conv.clone(),
                ts: m.ts,
                record: record.clone(),
            }),
            _ => None,
        };
        let mut log: Vec<CallLogEntry> = self
            .conversations()
            .filter(|c| !self.is_hidden(&c.id))
            .filter_map(|c| Some((&c.id, self.messages(&c.id)?)))
            .flat_map(|(conv, window)| window.iter().filter_map(move |m| entry(conv, m)))
            .collect();
        // Those let go of to save memory, unless read back since.
        log.extend(self.trimmed_calls.iter().filter_map(|c| {
            let listed = self.conversations.contains_key(&c.conv) && !self.is_hidden(&c.conv);
            let back = c.line.server_id.as_ref().is_some_and(|id| {
                self.messages(&c.conv)
                    .is_some_and(|w| w.by_server_id(id).is_some())
            });
            (listed && !back).then(|| entry(&c.conv, &c.line)).flatten()
        }));
        log.sort_by_key(|e| std::cmp::Reverse(e.ts.millis()));
        log.truncate(CALL_LOG_LIMIT);
        log
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;
    use crate::domain::{Account, Conversation};

    #[test]
    fn the_history_is_newest_first_and_leaves_hidden_chats_out() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let direct = |id: &str| {
            let kind = ConversationKind::Direct {
                peer: UserId::new(id),
            };
            Conversation::new(ConvId::new(id), kind, id)
        };
        s.apply(ClientEvent::ConversationsLoaded(vec![
            direct("lan"),
            direct("an"),
        ]));
        for (conv, at, outcome) in [
            ("lan", 1_000, CallOutcome::Missed),
            ("an", 2_000_000, CallOutcome::Completed),
        ] {
            let record = CallRecord {
                outgoing: outcome == CallOutcome::Completed,
                video: false,
                outcome,
                duration_s: 0,
            };
            s.call_ended(
                None,
                &ConvId::new(conv),
                UserId::new(conv),
                record,
                Timestamp(at),
            );
        }
        let chats = |s: &State| -> Vec<String> {
            s.call_log()
                .iter()
                .map(|e| e.conv.as_str().to_owned())
                .collect()
        };
        assert_eq!(chats(&s), ["an", "lan"]);
        let _ = s.hide_conversation(&ConvId::new("an"), true);
        assert_eq!(chats(&s), ["lan"]);
    }
}
