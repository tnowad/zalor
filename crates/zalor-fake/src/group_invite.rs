//! Phone lookups and invitations in the demo backend: a number ending in 0 has nobody behind
//! it, every other one finds someone; invitations succeed.

use std::sync::Arc;

use zalor_model::group_invite::{InviteCommand, InviteEvent};
use zalor_model::{ClientEvent, Profile, UserId};

use crate::fake::Shared;

pub(super) fn command(shared: &Arc<Shared>, command: InviteCommand) {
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
