//! The row menu's account-side extras on [`State`]: server-side mutes, nicknames, the hidden-chat
//! PIN and its list, and reports (`docs/re/chat-list-actions.md` §10 to §13).

use super::State;
use crate::domain::{Conversation, ConversationKind, Profile};
use crate::event::Command;
use crate::ids::{ConvId, Timestamp, UserId};
use crate::list_actions::{
    HiddenPin, ListCommand, ListEvent, MuteUpdate, ReportReason, ReportState, Undo, is_valid_pin,
    pin_hash,
};

impl State {
    // ---- mutes ---------------------------------------------------------------------------------

    /// The command that mirrors a mute decision of the settings on the server: `until_ms` is the
    /// end of the mute ([`MUTE_FOREVER`](crate::list_actions::MUTE_FOREVER) for none), `None` turns notifications on.
    pub fn mute_command(&self, conv: &ConvId, until_ms: Option<i64>, now: Timestamp) -> Command {
        Command::List(ListCommand::SetMute {
            conv: conv.clone(),
            until_ms,
            now_ms: now.millis(),
        })
    }

    /// The mute changes from the server that [`Self::take_mute_updates`] has not taken yet.
    pub fn pending_mute_updates(&self) -> &[MuteUpdate] {
        &self.list.mute_inbox
    }

    /// The mute changes the server reported since the last call, for the settings to apply.
    pub fn take_mute_updates(&mut self) -> Vec<MuteUpdate> {
        std::mem::take(&mut self.list.mute_inbox)
    }

    // ---- nicknames -----------------------------------------------------------------------------

    /// The nickname given to `user`, if any.
    pub fn nickname(&self, user: &UserId) -> Option<&str> {
        self.list.nicknames.get(user).map(String::as_str)
    }

    /// The Zalo name of `user`, under the nickname (the name shown when there is none).
    pub fn real_name(&self, user: &UserId) -> Option<&str> {
        self.list
            .real_names
            .get(user)
            .map(String::as_str)
            .or_else(|| self.profiles.get(user).map(|p| p.display_name.as_str()))
    }

    /// Gives `user` a nickname (empty takes it away). The name changes everywhere at once; a
    /// failure puts the old one back. `None` when nothing changes.
    pub fn set_nickname(&mut self, user: &UserId, nickname: &str) -> Option<Command> {
        self.account()?;
        let nickname = nickname.trim();
        let prev = self.list.nicknames.get(user).cloned();
        if prev.as_deref().unwrap_or_default() == nickname {
            return None;
        }
        self.apply_nickname(user, (!nickname.is_empty()).then_some(nickname));
        let ticket = self.ticket(Undo::Nickname {
            user: user.clone(),
            prev,
        });
        Some(Command::List(ListCommand::SetNickname {
            ticket,
            user: user.clone(),
            nickname: nickname.to_owned(),
        }))
    }

    /// Records `nickname` for `user` (or forgets it) and rewrites the names it covers: the
    /// profile and the 1-1 conversation with them.
    pub(super) fn apply_nickname(&mut self, user: &UserId, nickname: Option<&str>) {
        if let Some(nick) = nickname {
            if let Some(p) = self.profiles.get_mut(user) {
                if !self.list.real_names.contains_key(user) && p.display_name != nick {
                    self.list
                        .real_names
                        .insert(user.clone(), p.display_name.clone());
                }
                nick.clone_into(&mut p.display_name);
            }
            self.list.nicknames.insert(user.clone(), nick.to_owned());
        } else {
            self.list.nicknames.remove(user);
            if let Some(real) = self.list.real_names.remove(user)
                && let Some(p) = self.profiles.get_mut(user)
            {
                p.display_name = real;
            }
        }
        let name = self.profiles.get(user).map(|p| p.display_name.clone());
        let mut changed = false;
        for c in self.conversations.values_mut() {
            if matches!(&c.kind, ConversationKind::Direct { peer } if peer == user)
                && let Some(name) = &name
                && &c.name != name
            {
                c.name.clone_from(name);
                c.rev += 1;
                changed = true;
            }
        }
        if changed {
            self.resort();
        }
    }

    /// Puts `profile` in, under its nickname when it has one.
    pub(super) fn put_profile(&mut self, mut profile: Profile, replace: bool) {
        let user = profile.user_id.clone();
        if !replace && self.profiles.contains_key(&user) {
            return;
        }
        if let Some(nick) = self.list.nicknames.get(&user).cloned() {
            if profile.display_name != nick {
                self.list
                    .real_names
                    .insert(user.clone(), profile.display_name.clone());
            }
            profile.display_name = nick;
        }
        self.profiles.insert(user, profile);
    }

    /// Puts the nicknames over conversation names that were loaded after them.
    pub(super) fn reapply_nicknames(&mut self) {
        let mut changed = false;
        for c in self.conversations.values_mut() {
            if let ConversationKind::Direct { peer } = &c.kind
                && let Some(nick) = self.list.nicknames.get(peer)
                && &c.name != nick
            {
                if !self.list.real_names.contains_key(peer) {
                    self.list.real_names.insert(peer.clone(), c.name.clone());
                }
                c.name.clone_from(nick);
                c.rev += 1;
                changed = true;
            }
        }
        if changed {
            self.resort();
        }
    }

    // ---- hidden chats and their PIN ------------------------------------------------------------

    /// What is known of the hidden-chat PIN.
    pub fn hidden_pin(&self) -> &HiddenPin {
        &self.list.hidden_pin
    }

    /// Whether `text` is the hidden-chat PIN (the viewer opens when it is typed in the search).
    pub fn is_hidden_pin(&self, text: &str) -> bool {
        match &self.list.hidden_pin {
            HiddenPin::Set(hash) => {
                is_valid_pin(text) && hash.eq_ignore_ascii_case(&pin_hash(text))
            }
            _ => false,
        }
    }

    /// The hidden conversations, newest first.
    pub fn hidden_conversations(&self) -> Vec<&Conversation> {
        let mut list: Vec<&Conversation> = self
            .list
            .hidden
            .iter()
            .filter_map(|id| self.conversations.get(id))
            .collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
        list
    }

    /// Sets or changes the hidden-chat PIN (four digits). The PIN shows as set when the server
    /// confirms ([`ListEvent::HiddenPin`]).
    pub fn set_hidden_pin(&mut self, pin: &str) -> Option<Command> {
        self.account()?;
        if !is_valid_pin(pin) {
            return None;
        }
        let ticket = self.ticket(Undo::HiddenPin);
        Some(Command::List(ListCommand::SetHiddenPin {
            ticket,
            hash: pin_hash(pin),
        }))
    }

    // ---- report --------------------------------------------------------------------------------

    /// How the last report stands.
    pub fn report_status(&self) -> Option<&ReportState> {
        self.list.report.as_ref()
    }

    /// Forgets the last report's outcome (the dialog closed).
    pub fn clear_report(&mut self) {
        if !matches!(self.list.report, Some(ReportState::Sending(_))) {
            self.list.report = None;
        }
    }

    /// Reports the person or group of `conv`. "Other" needs a text. `None` when the
    /// conversation cannot be reported or a report is still going out.
    pub fn report_conversation(
        &mut self,
        conv: &ConvId,
        reason: ReportReason,
        text: &str,
    ) -> Option<Command> {
        self.account()?;
        self.conversations.get(conv)?;
        let text = text.trim();
        if (reason == ReportReason::Other && text.is_empty())
            || matches!(self.list.report, Some(ReportState::Sending(_)))
        {
            return None;
        }
        let ticket = self.ticket(Undo::Report);
        self.list.report = Some(ReportState::Sending(ticket));
        Some(Command::List(ListCommand::Report {
            ticket,
            conv: conv.clone(),
            reason: reason.code(),
            text: text.to_owned(),
        }))
    }

    // ---- events --------------------------------------------------------------------------------

    pub(super) fn apply_row_event(&mut self, event: ListEvent) {
        match event {
            ListEvent::MutesLoaded(entries) => {
                self.list.mute_inbox.push(MuteUpdate::Replace(entries));
            }
            ListEvent::MuteChanged { conv, until_ms } => {
                self.list
                    .mute_inbox
                    .push(MuteUpdate::One { conv, until_ms });
            }
            ListEvent::NicknamesLoaded(all) => {
                let gone: Vec<UserId> = self
                    .list
                    .nicknames
                    .keys()
                    .filter(|u| !all.iter().any(|(id, _)| id == *u))
                    .cloned()
                    .collect();
                for user in gone {
                    self.apply_nickname(&user, None);
                }
                for (user, nick) in all {
                    self.apply_nickname(&user, Some(&nick));
                }
            }
            ListEvent::HiddenPin(pin) => {
                self.list.hidden_pin = match pin {
                    Some(hash) if !hash.is_empty() => HiddenPin::Set(hash),
                    _ => HiddenPin::NotSet,
                };
            }
            ListEvent::Reported { ticket } => {
                self.list.undo.remove(&ticket);
                self.list.report = Some(ReportState::Sent);
            }
            _ => {}
        }
    }

    /// An error of an action without a state to restore: the error line, and for a report the
    /// dialog's own outcome.
    pub(super) fn row_action_failed(&mut self, undo: &Undo, error: &str) {
        if matches!(undo, Undo::Report) {
            self.list.report = Some(ReportState::Failed(error.to_owned()));
        }
    }
}
