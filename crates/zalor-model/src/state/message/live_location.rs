//! The end of a live location (`chat.msg.update` with `live.location.end`): it changes the
//! message that started the sharing, in place. Nothing in docs/re says how positions in between
//! arrive, so none are applied.

use super::State;
use crate::HistoryOp;
use crate::content::Location;
use crate::domain::{IncomingMessage, MessageBody, Preview};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};

/// How many ends of messages not loaded yet are remembered.
const MAX_EARLY_ENDS: usize = 64;

/// An end that arrived before its message (history is paged newest first).
#[derive(Clone, PartialEq, Eq)]
pub struct LiveEnd {
    target: MsgId,
    sender: UserId,
    lat: String,
    lng: String,
    at: Timestamp,
}

zalo_redact::redacted_debug!(struct LiveEnd { target, sender, at });

impl LiveEnd {
    /// The message whose sharing this ends.
    pub fn target(&self) -> &MsgId {
        &self.target
    }

    /// Ends the sharing `body` shows, when it is `sender`'s live location: nobody else can end
    /// or move it.
    pub fn apply(&self, sender: &UserId, body: &mut MessageBody) -> bool {
        let MessageBody::Location(place) = body else {
            return false;
        };
        let Some(live) = place.live.as_mut() else {
            return false;
        };
        if *sender != self.sender || live.ended_at.is_some() {
            return false;
        }
        live.ended_at = Some(self.at);
        let last = Location {
            lat: self.lat.clone(),
            lng: self.lng.clone(),
            ..Location::default()
        };
        if last.coords().is_some() {
            place.lat = last.lat;
            place.lng = last.lng;
        }
        true
    }
}

impl State {
    /// Applies `message` if it is an update of a live location, which is never a message of its
    /// own. Returns whether it was one.
    pub(in crate::state) fn live_update(
        &mut self,
        conv: &ConvId,
        message: &IncomingMessage,
    ) -> bool {
        let MessageBody::Location(place) = &message.body else {
            return false;
        };
        let Some(target) = place.update_of() else {
            return false;
        };
        if target.as_str().is_empty() {
            return true;
        }
        let end = LiveEnd {
            target: target.clone(),
            sender: message.sender.clone(),
            lat: place.lat.clone(),
            lng: place.lng.clone(),
            at: message.ts,
        };
        let loaded = self
            .windows
            .get_mut(conv)
            .and_then(|w| w.uid_for_server(target).map(|uid| (w, uid)));
        let Some((window, uid)) = loaded else {
            if !self
                .live_ends
                .iter()
                // Per sender: an end from somebody else must not stand in the sharer's way.
                .any(|(c, e)| c == conv && e.target == end.target && e.sender == end.sender)
            {
                if self.live_ends.len() >= MAX_EARLY_ENDS {
                    self.live_ends.pop_front();
                }
                // The message may be in the history without being on screen.
                self.log_history(HistoryOp::LiveEnd {
                    conv: conv.clone(),
                    end: end.clone(),
                });
                self.live_ends.push_back((conv.clone(), end));
            }
            return true;
        };
        // An end that changes nothing must not count as a change of the row.
        let ends = window.by_uid(uid).is_some_and(|m| {
            let mut body = m.body.clone();
            end.apply(&m.sender, &mut body)
        });
        if !ends {
            return true;
        }
        let updated = window
            .update(uid, |m| {
                end.apply(&m.sender, &mut m.body);
            })
            .cloned();
        if let Some(m) = updated {
            if let Some(c) = self.conversations.get_mut(conv)
                && c.last_message.as_ref().is_some_and(|p| p.ts == m.ts)
            {
                c.last_message = Some(Preview {
                    sender: m.sender.clone(),
                    text: m.body.preview_text(),
                    ts: m.ts,
                });
                c.rev += 1;
            }
            self.log_message(conv, uid);
        }
        true
    }

    /// Applies an end that came before `incoming`.
    pub(in crate::state) fn apply_early_end(&self, conv: &ConvId, incoming: &mut IncomingMessage) {
        for (c, end) in &self.live_ends {
            if c == conv && end.target == incoming.server_id {
                end.apply(&incoming.sender, &mut incoming.body);
            }
        }
    }
}

/// [`State`]'s handling for a plain list, for what reads stored messages without a `State` (the
/// command line's export and history): updates are taken out and applied to their messages.
pub fn fold_live_updates(messages: &mut Vec<IncomingMessage>) {
    let mut ends = Vec::new();
    messages.retain(|m| match &m.body {
        MessageBody::Location(place) => match place.update_of() {
            Some(target) => {
                ends.push(LiveEnd {
                    target: target.clone(),
                    sender: m.sender.clone(),
                    lat: place.lat.clone(),
                    lng: place.lng.clone(),
                    at: m.ts,
                });
                false
            }
            None => true,
        },
        _ => true,
    });
    for end in ends {
        if let Some(m) = messages.iter_mut().find(|m| m.server_id == end.target) {
            end.apply(&m.sender, &mut m.body);
        }
    }
}

#[cfg(test)]
#[path = "live_location_tests.rs"]
mod tests;
