//! Group administration in the demo backend: every command succeeds and comes back as the event
//! the real backend would send. Nothing leaves the machine.

use std::sync::Arc;

use zalor_model::group_admin::{GroupLink, GroupSettings, JoinOutcome, JoinRequest, LinkPreview};
use zalor_model::group_invite::{InviteCommand, InviteEvent};
use zalor_model::{AdminCommand, AdminEvent, ClientEvent, Profile, UserId};

use crate::fake::{Shared, now};
use zalor_model::group_stats::DayStats;

const DEMO_LINK: &str = "https://zalo.me/g/demo0001";

pub(super) fn command(shared: &Arc<Shared>, command: AdminCommand) {
    let event = match command {
        AdminCommand::Load { conv } => AdminEvent::Loaded {
            conv,
            description: String::new(),
            settings: GroupSettings {
                enable_msg_history: true,
                ..GroupSettings::default()
            },
            link: Some(GroupLink {
                enabled: true,
                url: Some(DEMO_LINK.into()),
                expires: None,
            }),
            pending: vec![JoinRequest {
                user: UserId::new("pending-1"),
                name: "Thu Hà".into(),
                avatar_url: None,
            }],
            blocked: Vec::new(),
            profiles: Vec::new(),
        },
        AdminCommand::Analyze { conv } => AdminEvent::Analyzed {
            conv,
            days: (0..14)
                .map(|n: u32| DayStats {
                    time: now().millis() - i64::from(13 - n) * 86_400_000,
                    total: u64::from(40 + n * 3),
                    text: u64::from(30 + n * 2),
                    photo: u64::from(n),
                    active_users: u64::from(8 + n % 4),
                    new_users: u64::from(n % 3),
                    ..DayStats::default()
                })
                .collect(),
        },
        AdminCommand::Rename { conv, name } => AdminEvent::Renamed { conv, name },
        AdminCommand::SetDescription { conv, description } => {
            AdminEvent::DescriptionChanged { conv, description }
        }
        AdminCommand::SetAvatar { conv, .. } => AdminEvent::AvatarChanged { conv, url: None },
        AdminCommand::SetDeputy { conv, user, deputy } => AdminEvent::RoleChanged {
            conv,
            users: vec![user],
            deputy,
        },
        AdminCommand::TransferOwner { conv, user } => {
            AdminEvent::OwnerChanged { conv, owner: user }
        }
        AdminCommand::Remove { conv, users } => AdminEvent::MembersRemoved {
            conv,
            users,
            blocked: false,
        },
        AdminCommand::Block { conv, users } => AdminEvent::MembersRemoved {
            conv,
            users,
            blocked: true,
        },
        AdminCommand::Unblock { conv, users } => AdminEvent::Unblocked { conv, users },
        AdminCommand::UpdateSettings { conv, settings } => {
            AdminEvent::SettingsChanged { conv, settings }
        }
        AdminCommand::Review {
            conv,
            users,
            approve,
        } => AdminEvent::RequestsReviewed {
            conv,
            users,
            approve,
        },
        AdminCommand::EnableLink { conv } => AdminEvent::LinkChanged {
            conv,
            link: GroupLink {
                enabled: true,
                url: Some(DEMO_LINK.into()),
                expires: None,
            },
        },
        AdminCommand::DisableLink { conv } => AdminEvent::LinkChanged {
            conv,
            link: GroupLink::default(),
        },
        AdminCommand::PreviewLink { link } => AdminEvent::LinkPreviewed(LinkPreview {
            link,
            name: "Nhóm demo".into(),
            description: "Một nhóm để thử.".into(),
            members: 24,
            avatar_url: None,
        }),
        AdminCommand::JoinLink { link } => AdminEvent::Joined {
            link,
            outcome: JoinOutcome::Waiting,
        },
        AdminCommand::Leave { conv, .. }
        | AdminCommand::Disband { conv }
        | AdminCommand::HandOverAndLeave { conv, .. } => AdminEvent::Left { conv },
    };
    shared.emit(ClientEvent::GroupAdmin(event));
}

// Phone lookups and invitations in the demo backend: a number ending in 0 has nobody behind it, every other one finds someone; invitations succeed.

pub(super) fn invite(shared: &Arc<Shared>, command: InviteCommand) {
    let emit = |e| shared.emit(ClientEvent::Invite(e));
    match command {
        InviteCommand::FindPhones { phones } => {
            let (missing, hits): (Vec<String>, Vec<String>) =
                phones.iter().cloned().partition(|p| p.ends_with('0'));
            let found = hits
                .into_iter()
                .map(|p| Profile {
                    user_id: UserId::new(format!("phone-{p}")),
                    display_name: format!("Bạn {p}"),
                    avatar_url: None,
                })
                .collect();
            emit(InviteEvent::PhonesFound {
                asked: phones,
                found,
                missing,
            });
        }
        InviteCommand::ToGroups { user, groups } => emit(InviteEvent::AddedToGroups {
            user,
            added: groups,
            refused: Vec::new(),
        }),
    }
}
