//! Group administration in [`State`]: who may do what, checked before a command leaves, and
//! what [`AdminEvent`]s change (`docs/re/group-admin.md`).

use super::State;
use crate::compose::GroupMembers;
use crate::domain::ConversationKind;
use crate::event::Command;
use crate::group_admin::{
    Action, AdminCommand, AdminEvent, AdminFailure, AdminWhat, GroupAdmin, GroupSettings, Manage,
    NOT_ALLOWED, Role,
};
use crate::ids::{ConvId, UserId};

impl State {
    pub fn group_admin(&self) -> &GroupAdmin {
        &self.group_admin
    }

    /// The role of `user` in `conv`; a member while the roster is not loaded.
    pub fn role_of(&self, conv: &ConvId, user: &UserId) -> Role {
        Role::of(self.composer.members(conv), user)
    }

    /// The role of the account in `conv`.
    pub fn my_role(&self, conv: &ConvId) -> Role {
        self.account()
            .map_or(Role::Member, |a| self.role_of(conv, &a.user_id))
    }

    /// The group's settings (all off until loaded).
    pub fn group_settings(&self, conv: &ConvId) -> GroupSettings {
        self.group_admin
            .info(conv)
            .map(|i| i.settings)
            .unwrap_or_default()
    }

    /// Whether `conv` is a community.
    pub fn is_community(&self, conv: &ConvId) -> bool {
        self.group_admin.info(conv).is_some_and(|i| i.community)
    }

    /// A community that hides its member list from the account: it may not call the group, and
    /// its search picks only the owner's, the deputies' and the account's own messages.
    pub fn community_restricted(&self, conv: &ConvId) -> bool {
        self.is_community(conv) && !self.may(conv, Action::ViewMembers)
    }

    /// Whether the account may `action` in `conv` under its settings.
    pub fn may(&self, conv: &ConvId, action: Action) -> bool {
        self.my_role(conv).may(action, &self.group_settings(conv))
    }

    /// Checks `command` against the account's role and, when allowed, returns the
    /// [`Command`] to send. When it is not allowed (or `conv` is not a group) the failure is
    /// recorded ([`GroupAdmin::failure`]) and `None` comes back.
    pub fn admin_command(&mut self, command: AdminCommand) -> Option<Command> {
        self.account()?;
        if let Some(conv) = command.conv()
            && !self
                .conversation(conv)
                .is_some_and(crate::Conversation::is_group)
        {
            self.admin_failed(Some(conv.clone()), command.what(), "not a group");
            return None;
        }
        if !self.admin_allowed(&command) {
            self.admin_failed(command.conv().cloned(), command.what(), NOT_ALLOWED);
            return None;
        }
        Some(Command::GroupAdmin(command))
    }

    fn admin_allowed(&self, command: &AdminCommand) -> bool {
        let me = self.my_role(command.conv().unwrap_or(&ConvId::new("")));
        let settings = command
            .conv()
            .map(|c| self.group_settings(c))
            .unwrap_or_default();
        let all = |conv: &ConvId, users: &[UserId], what: Manage| {
            !users.is_empty()
                && users
                    .iter()
                    .all(|u| me.may_manage(what, self.role_of(conv, u)))
        };
        match command {
            AdminCommand::Load { .. }
            | AdminCommand::PreviewLink { .. }
            | AdminCommand::JoinLink { .. }
            | AdminCommand::Leave { .. } => true,
            AdminCommand::Rename { .. }
            | AdminCommand::SetDescription { .. }
            | AdminCommand::SetAvatar { .. } => me.may(Action::ChangeInfo, &settings),
            AdminCommand::SetDeputy { conv, user, deputy } => {
                let what = if *deputy {
                    Manage::MakeDeputy
                } else {
                    Manage::RemoveDeputy
                };
                me.may_manage(what, self.role_of(conv, user))
            }
            AdminCommand::TransferOwner { conv, user } => {
                Some(user) != self.account().map(|a| &a.user_id)
                    && me.may_manage(Manage::TransferOwner, self.role_of(conv, user))
            }
            AdminCommand::HandOverAndLeave { conv, user, .. } => {
                Some(user) != self.account().map(|a| &a.user_id)
                    && me.may_manage(Manage::TransferOwner, self.role_of(conv, user))
            }
            AdminCommand::Remove { conv, users } | AdminCommand::Block { conv, users } => {
                all(conv, users, Manage::Remove)
            }
            AdminCommand::Unblock { .. }
            | AdminCommand::UpdateSettings { .. }
            | AdminCommand::Review { .. }
            | AdminCommand::EnableLink { .. }
            | AdminCommand::DisableLink { .. } => me.may(Action::Manage, &settings),
            AdminCommand::Disband { .. } => me.may(Action::Disband, &settings),
            AdminCommand::Analyze { conv } => me.is_admin() && self.is_community(conv),
        }
    }

    /// The last failed admin command, once: the dialog that sent it says what went wrong.
    pub fn take_admin_failure(&mut self) -> Option<AdminFailure> {
        self.group_admin.take_failure()
    }

    fn admin_failed(&mut self, conv: Option<ConvId>, what: AdminWhat, reason: &str) {
        self.group_admin.last_failure = Some(AdminFailure {
            conv,
            what,
            reason: reason.to_owned(),
        });
        self.group_admin.revision += 1;
    }

    /// Applies an [`AdminEvent`].
    #[allow(clippy::too_many_lines)] // one arm per event
    pub(in crate::state) fn apply_group_admin(&mut self, event: AdminEvent) {
        match event {
            AdminEvent::Community { conv, community } => {
                self.group_admin.entry(&conv).community = community;
            }
            AdminEvent::Analyzed { conv, days } => {
                self.group_admin.entry(&conv).stats = Some(days);
            }
            AdminEvent::Loaded {
                conv,
                description,
                settings,
                link,
                pending,
                blocked,
                profiles,
            } => {
                for p in profiles {
                    self.profiles.entry(p.user_id.clone()).or_insert(p);
                }
                let info = self.group_admin.entry(&conv);
                info.description = description;
                info.settings = settings;
                if link.is_some() {
                    info.link = link;
                }
                info.pending = pending;
                info.blocked = blocked;
                info.loaded = true;
            }
            AdminEvent::Renamed { conv, name } => {
                if let Some(c) = self.conversations.get_mut(&conv) {
                    c.name = name;
                    c.rev += 1;
                }
            }
            AdminEvent::DescriptionChanged { conv, description } => {
                self.group_admin.entry(&conv).description = description;
            }
            AdminEvent::AvatarChanged { conv, url } => {
                if let Some(c) = self.conversations.get_mut(&conv) {
                    c.avatar_url = url;
                    c.rev += 1;
                }
            }
            AdminEvent::RoleChanged {
                conv,
                users,
                deputy,
            } => self.roles_changed(&conv, &users, deputy),
            AdminEvent::OwnerChanged { conv, owner } => self.owner_changed(&conv, &owner),
            AdminEvent::MembersJoined {
                conv,
                users,
                profiles,
            } => {
                for p in profiles {
                    self.profiles.entry(p.user_id.clone()).or_insert(p);
                }
                let fresh: Vec<UserId> = users
                    .into_iter()
                    .filter(|u| {
                        !self
                            .composer
                            .members(&conv)
                            .is_some_and(|m| m.members.contains(u))
                    })
                    .collect();
                self.composer.add_members(&conv, &fresh);
                self.count_members(&conv, i64::try_from(fresh.len()).unwrap_or(0));
            }
            AdminEvent::MembersRemoved {
                conv,
                users,
                blocked,
            } => self.members_removed(&conv, &users, blocked),
            AdminEvent::Unblocked { conv, users } => {
                self.group_admin
                    .entry(&conv)
                    .blocked
                    .retain(|b| !users.contains(&b.user));
            }
            AdminEvent::SettingsChanged { conv, settings } => {
                self.group_admin.entry(&conv).settings = settings;
            }
            AdminEvent::LinkChanged { conv, link } => {
                self.group_admin.entry(&conv).link = Some(link);
            }
            AdminEvent::JoinRequested { conv, requests } => {
                let info = self.group_admin.entry(&conv);
                for r in requests {
                    if let Some(old) = info.pending.iter_mut().find(|p| p.user == r.user) {
                        if old.name.is_empty() {
                            *old = r;
                        }
                    } else {
                        info.pending.push(r);
                    }
                }
            }
            AdminEvent::RequestsReviewed { conv, users, .. } => {
                self.group_admin
                    .entry(&conv)
                    .pending
                    .retain(|p| !users.contains(&p.user));
            }
            AdminEvent::Left { conv } => self.forget_group(&conv),
            AdminEvent::Disbanded { conv } => {
                self.planned_stop_sends(&conv);
                self.planner_left(&conv);
                self.group_admin.entry(&conv).disbanded = true;
            }
            AdminEvent::LinkPreviewed(preview) => {
                self.group_admin.join_preview = Some(preview);
                self.group_admin.revision += 1;
            }
            AdminEvent::Joined { link, outcome } => {
                self.group_admin.join_outcome = Some((link, outcome));
                self.group_admin.join_preview = None;
                self.group_admin.revision += 1;
            }
            AdminEvent::Failed(failure) => {
                self.group_admin.last_failure = Some(failure);
                self.group_admin.revision += 1;
            }
        }
    }

    /// Changes the displayed member count of `conv` by `delta`.
    fn count_members(&mut self, conv: &ConvId, delta: i64) {
        if delta == 0 {
            return;
        }
        if let Some(c) = self.conversations.get_mut(conv)
            && let ConversationKind::Group { member_count } = &mut c.kind
        {
            let now = i64::from(*member_count) + delta;
            *member_count = u32::try_from(now.max(0)).unwrap_or(u32::MAX);
            c.rev += 1;
        }
    }

    /// Edits the loaded roster of `conv` (nothing happens while it is not loaded).
    fn edit_roster(&mut self, conv: &ConvId, f: impl FnOnce(&mut GroupMembers)) {
        if let Some(mut roster) = self.composer.members(conv).cloned() {
            f(&mut roster);
            self.composer.members_loaded(conv.clone(), roster);
            self.group_admin.revision += 1;
        }
    }

    fn roles_changed(&mut self, conv: &ConvId, users: &[UserId], deputy: bool) {
        self.edit_roster(conv, |r| {
            for u in users {
                if r.owner.as_ref() == Some(u) {
                    continue;
                }
                if deputy {
                    if !r.admins.contains(u) {
                        r.admins.push(u.clone());
                    }
                    if !r.members.contains(u) {
                        r.members.push(u.clone());
                    }
                } else {
                    r.admins.retain(|a| a != u);
                }
            }
        });
    }

    fn owner_changed(&mut self, conv: &ConvId, owner: &UserId) {
        self.edit_roster(conv, |r| {
            if r.owner.as_ref() == Some(owner) {
                return;
            }
            // The old owner is a plain member now.
            r.owner = Some(owner.clone());
            r.admins.retain(|a| a != owner);
            if !r.members.contains(owner) {
                r.members.push(owner.clone());
            }
        });
    }

    fn members_removed(&mut self, conv: &ConvId, users: &[UserId], blocked: bool) {
        let mut gone = 0;
        self.edit_roster(conv, |r| {
            let before = r.members.len();
            r.members.retain(|m| !users.contains(m));
            r.admins.retain(|a| !users.contains(a));
            gone = before - r.members.len();
        });
        let me = self.account().map(|a| a.user_id.clone());
        let names: Vec<(UserId, String, Option<String>)> = users
            .iter()
            .map(|u| {
                let p = self.profile(u);
                (
                    u.clone(),
                    self.display_name(u).to_owned(),
                    p.and_then(|p| p.avatar_url.clone()),
                )
            })
            .collect();
        let removed_me = me.is_some_and(|me| users.contains(&me));
        let info = self.group_admin.entry(conv);
        info.pending.retain(|p| !users.contains(&p.user));
        if blocked {
            for (user, name, avatar_url) in names {
                if !info.blocked.iter().any(|b| b.user == user) {
                    info.blocked.push(crate::group_admin::BlockedMember {
                        user,
                        name,
                        avatar_url,
                    });
                }
            }
        }
        if removed_me {
            info.removed = true;
            self.planned_stop_sends(conv);
            self.planner_left(conv);
        }
        self.count_members(conv, -i64::try_from(gone).unwrap_or(0));
    }

    /// `conv` leaves the list with its messages (the account left, or the owner disbanded it
    /// here). No command is sent: the server already knows.
    fn forget_group(&mut self, conv: &ConvId) {
        self.planned_stop(conv);
        if let Some(c) = self.conversations.remove(conv) {
            self.log_history(crate::state::HistoryOp::DropChat {
                conv: conv.clone(),
                up_to: c.last_activity,
            });
        }
        self.drop_stars_of(conv);
        self.windows.remove(conv);
        self.order.retain(|id| id != conv);
        self.list.mentions.remove(conv);
        if self.active.as_ref() == Some(conv) {
            self.active = None;
        }
        self.group_admin.forget(conv);
        self.planner_left(conv);
        self.planner_scrub(conv, None);
    }
}
