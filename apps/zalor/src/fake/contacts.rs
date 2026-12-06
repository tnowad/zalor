//! Contacts in the demo backend: a few requests, a lookup that finds one person, and every
//! action succeeds. Nothing leaves the machine.

use std::sync::Arc;

use zalor_model::{
    Birthday, BlockedUser, ClientEvent, ContactsCommand, ContactsEvent, Details, FriendRequest,
    PersonCard, Relation, Resolution, UserId,
};

use super::{Shared, now};

fn request(id: &str, name: &str, message: &str) -> FriendRequest {
    FriendRequest {
        user: UserId::new(id),
        name: name.into(),
        avatar_url: None,
        message: message.into(),
        at: Some(now()),
    }
}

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
            emit(ContactsEvent::BlockedLoaded(Vec::new()));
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
        ContactsCommand::SendRequest { user, message } => {
            emit(ContactsEvent::RequestResolved {
                request: Some(FriendRequest {
                    message,
                    ..request(user.as_str(), "Người lạ", "")
                }),
                user,
                resolution: Resolution::Sent,
            });
        }
        ContactsCommand::Accept { user } => emit(ContactsEvent::RequestResolved {
            user,
            resolution: Resolution::Accepted,
            request: None,
        }),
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
        ContactsCommand::LoadDetails { user } => emit(ContactsEvent::DetailsLoaded {
            user,
            details: Details {
                card: None,
                mutual_groups: Vec::new(),
                relation: Relation::Stranger,
                loaded: true,
            },
        }),
    }
}
