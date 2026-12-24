//! Contacts in the demo backend: a few requests, a lookup that finds one person, and every
//! action succeeds. Nothing leaves the machine.

use std::sync::Arc;

use zalor_model::{
    Birthday, BlockedUser, ClientEvent, ContactsCommand, ContactsEvent, Details, FriendRequest,
    GroupInvitation, PersonCard, Relation, RequestSource, Resolution, Suggestion, UserId,
};

use crate::fake::{Shared, now};

fn request(id: &str, name: &str, message: &str) -> FriendRequest {
    FriendRequest {
        user: UserId::new(id),
        name: name.into(),
        avatar_url: None,
        message: message.into(),
        at: Some(now()),
        source: Some(RequestSource::Phone),
    }
}

#[allow(clippy::too_many_lines)] // one arm per command
pub(super) fn command(shared: &Arc<Shared>, command: ContactsCommand) {
    let emit = |e| shared.emit(ClientEvent::Contacts(e));
    match command {
        ContactsCommand::Load => {
            emit(ContactsEvent::RequestsLoaded {
                received: vec![
                    request("req-1", "Minh Châu", "Chào bạn, mình là Châu."),
                    request("req-2", "Quốc Bảo", ""),
                ],
                sent: vec![request("sent-1", "Thu Hà", "Kết bạn nhé!")],
            });
            emit(ContactsEvent::SuggestionsLoaded(vec![Suggestion {
                user: UserId::new("sug-1"),
                name: "Gia Hân".into(),
                avatar_url: None,
                src: 1,
                kind: 1,
            }]));
            emit(ContactsEvent::OnlineFriends(vec![UserId::new("demo")]));
            emit(ContactsEvent::UnseenRequests(vec![UserId::new("req-2")]));
            emit(ContactsEvent::BlockedLoaded(Vec::new()));
            emit(ContactsEvent::FriendsLoaded(vec![(
                UserId::new("demo"),
                "84912345678".into(),
            )]));
            emit(ContactsEvent::BirthdaysLoaded(
                Birthday::parse("15/06/1992", 0)
                    .map(|b| (UserId::new("demo"), b))
                    .into_iter()
                    .collect(),
            ));
        }
        ContactsCommand::LoadBlocked => emit(ContactsEvent::BlockedLoaded(Vec::new())),
        ContactsCommand::FindByPhone { phone } => emit(ContactsEvent::LookupDone {
            card: Some(PersonCard {
                user: UserId::new("found-1"),
                name: "Người lạ".into(),
                avatar_url: None,
                phone: Some(phone.clone()),
                birthday: None,
                gender: None,
                status: "Xin chào".into(),
            }),
            phone,
            relation: Relation::Stranger,
        }),
        // The demo has no QR code to draw.
        ContactsCommand::LoadMyQr => emit(ContactsEvent::MyQr(String::new())),
        ContactsCommand::SetOaBlocked { user, blocked } => {
            emit(ContactsEvent::OaBlockChanged { user, blocked });
        }
        ContactsCommand::FindByUsername { username } => emit(ContactsEvent::LookupDone {
            card: Some(PersonCard {
                user: UserId::new("found-2"),
                name: username.clone(),
                avatar_url: None,
                phone: None,
                birthday: None,
                gender: None,
                status: String::new(),
            }),
            phone: username,
            relation: Relation::Stranger,
        }),
        ContactsCommand::DismissSuggestion { user, .. } => {
            emit(ContactsEvent::SuggestionDismissed { user });
        }
        ContactsCommand::SendRequest {
            user,
            message,
            hide_activities,
            ..
        } => {
            if hide_activities {
                emit(ContactsEvent::FeedBlockChanged {
                    user: user.clone(),
                    blocked: true,
                });
            }
            emit(ContactsEvent::RequestResolved {
                request: Some(FriendRequest {
                    message,
                    ..request(user.as_str(), "Người lạ", "")
                }),
                user,
                resolution: Resolution::Sent,
            });
        }
        ContactsCommand::Accept {
            user,
            hide_activities,
        } => {
            if hide_activities {
                emit(ContactsEvent::FeedBlockChanged {
                    user: user.clone(),
                    blocked: true,
                });
            }
            emit(ContactsEvent::RequestResolved {
                user,
                resolution: Resolution::Accepted,
                request: None,
            });
        }
        ContactsCommand::Decline { user } => emit(ContactsEvent::RequestResolved {
            user,
            resolution: Resolution::Declined,
            request: None,
        }),
        ContactsCommand::Undo { user } => emit(ContactsEvent::RequestResolved {
            user,
            resolution: Resolution::Undone,
            request: None,
        }),
        ContactsCommand::Block { user } => emit(ContactsEvent::BlockChanged {
            who: Some(BlockedUser {
                user: user.clone(),
                name: user.to_string(),
                avatar_url: None,
            }),
            user,
            blocked: true,
        }),
        ContactsCommand::Unblock { user } => emit(ContactsEvent::BlockChanged {
            user,
            blocked: false,
            who: None,
        }),
        ContactsCommand::SetFeedBlocked { user, blocked } => {
            emit(ContactsEvent::FeedBlockChanged { user, blocked });
        }
        ContactsCommand::Unfriend { user } => emit(ContactsEvent::FriendshipChanged {
            user,
            friends: false,
        }),
        // The demo has no server to tell.
        ContactsCommand::MarkRequestsSeen { .. } => {}
        ContactsCommand::LoadInvites => emit(ContactsEvent::InvitesLoaded(vec![GroupInvitation {
            group: "inv-1".into(),
            name: "Nhóm bạn học".into(),
            avatar_url: None,
            inviter: "Minh Châu".into(),
            members: 24,
            expires: None,
        }])),
        ContactsCommand::AcceptInvite { group } => emit(ContactsEvent::InviteResolved {
            group,
            accepted: true,
        }),
        ContactsCommand::DeclineInvite { group, .. } => emit(ContactsEvent::InviteResolved {
            group,
            accepted: false,
        }),
        ContactsCommand::LoadDetails { user } => emit(ContactsEvent::DetailsLoaded {
            user,
            details: Details {
                card: None,
                mutual_groups: Vec::new(),
                relation: Relation::Stranger,
                loaded: true,
                official: None,
                cover_url: None,
                full_avatar: None,
                username: "demo".into(),
            },
        }),
    }
}
