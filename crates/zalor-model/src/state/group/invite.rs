//! Invitation intents and events on [`State`] (`crate::group_invite`).

use super::State;
use crate::domain::ConversationKind;
use crate::event::Command;
use crate::group_invite::{
    InviteCommand, InviteEvent, InviteReport, Invites, PhoneLookup, ReportLine,
};
use crate::ids::{ConvId, UserId};
use crate::system_line::{encode, plural_s};

impl State {
    pub fn invites(&self) -> &Invites {
        &self.invites
    }

    /// The 1-1 conversation with `peer`, making an empty one if there is none, without opening
    /// it: where a group link is sent to somebody there is no chat with yet.
    pub fn ensure_direct(&mut self, peer: &UserId) -> Option<ConvId> {
        self.account()?;
        if self.my_id() == Some(peer) {
            return None;
        }
        let existing = self
            .direct_conversation(peer)
            .cloned()
            .or_else(|| self.direct_draft(peer));
        Some(existing.unwrap_or_else(|| self.make_draft(peer, None, None)))
    }

    pub fn dismiss_invite_report(&mut self) {
        self.invites.report = None;
    }

    /// Looks up the people behind `phones`. `None` when signed out or there is nothing to ask.
    pub fn find_phones(&mut self, phones: Vec<String>) -> Option<Command> {
        self.account()?;
        if phones.is_empty() {
            return None;
        }
        self.invites.lookup = None;
        Some(Command::Invite(InviteCommand::FindPhones { phones }))
    }

    /// Adds `user` to `groups`. Unknown ids and non-groups are left out.
    pub fn add_to_groups(&mut self, user: &UserId, groups: &[ConvId]) -> Option<Command> {
        self.account()?;
        if self.my_id() == Some(user) {
            return None;
        }
        let groups: Vec<ConvId> = groups
            .iter()
            .filter(|g| {
                self.conversation(g)
                    .is_some_and(|c| matches!(c.kind, ConversationKind::Group { .. }))
            })
            .cloned()
            .collect();
        (!groups.is_empty()).then(|| {
            Command::Invite(InviteCommand::ToGroups {
                user: user.clone(),
                groups,
            })
        })
    }

    pub(in crate::state) fn apply_invite(&mut self, event: InviteEvent) {
        match event {
            InviteEvent::PhonesFound {
                asked,
                found,
                missing,
            } => {
                let ids = found.iter().map(|p| p.user_id.clone()).collect();
                for p in found {
                    self.profiles.insert(p.user_id.clone(), p);
                }
                self.invites.lookup = Some(PhoneLookup {
                    asked,
                    found: ids,
                    missing,
                });
            }
            InviteEvent::AddedToGroups {
                user,
                added,
                refused,
            } => {
                for conv in &added {
                    self.members_joined(conv, std::slice::from_ref(&user));
                }
                if refused.is_empty() {
                    let n = added.len();
                    self.info = Some(encode(
                        &format!("Added to {n} group{}", plural_s(n)),
                        if n == 1 {
                            "info.added_group"
                        } else {
                            "info.added_groups"
                        },
                        &[("n", &n.to_string())],
                    ));
                } else {
                    self.invites.report = Some(InviteReport {
                        conv: None,
                        added: added.len(),
                        lines: refused
                            .into_iter()
                            .map(|r| ReportLine::Group(r.conv, r.problem))
                            .collect(),
                    });
                }
            }
            InviteEvent::Refused { conv, refused } => {
                if !refused.is_empty() {
                    self.invites.report = Some(InviteReport::of_people(conv, 0, &refused));
                }
            }
            InviteEvent::Failed { reason } => self.set_outside_error(reason),
        }
    }
}
