//! [`InviteCommand`]s as Zalo calls, and the server's refusals as reasons
//! (`docs/re/group-admin.md` §8).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `FindPhones` | `friend/profile/get`, once per number |
//! | `ToGroups` | `group/invite/multi` |

use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value};
use zalo_client::api::contacts::{FindUser, normalize_phone};
use zalo_client::api::group_invite::InviteMulti;
use zalo_client::{Error, Transport};
use zalo_realtime::ThreadKind;
use zalor_model::group_invite::{GroupRefusal, InviteCommand, InviteEvent, InviteProblem, Refusal};
use zalor_model::{ClientEvent, ConvId, Profile, UserId};

use super::{Live, map};

/// The most numbers one lookup asks for.
const MAX_PHONES: usize = 30;

impl<T: Transport + 'static> Live<T> {
    /// Whether `user` was found by phone number in this sign-in.
    pub(in crate::real) fn found_by_phone(&self, user: &str) -> bool {
        self.phone_found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(user)
    }

    fn invite(&self, event: InviteEvent) {
        self.emit(ClientEvent::Invite(event));
    }
}

/// `error_data` (error code -> member ids) as refusals.
pub(in crate::real) fn refusals(error_data: &Map<String, Value>) -> Vec<Refusal> {
    error_data
        .iter()
        .filter_map(|(code, ids)| {
            let users: Vec<UserId> = ids
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str().map(UserId::new))
                .collect();
            (!users.is_empty()).then(|| Refusal {
                problem: InviteProblem::from_code(code.parse().unwrap_or(0)),
                users,
            })
        })
        .collect()
}

/// The reason a whole invitation failed, when the server's code is one about the people.
pub(in crate::real) fn problem_of(e: &Error) -> Option<InviteProblem> {
    let code = e.api_code()?.code();
    Some(InviteProblem::from_code(code)).filter(|p| !matches!(p, InviteProblem::Other(_)))
}

pub(in crate::real) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: InviteCommand) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: InviteCommand) {
    match command {
        InviteCommand::FindPhones { phones } => find(&live, phones).await,
        InviteCommand::ToGroups { user, groups } => to_groups(&live, user, groups).await,
    }
}

async fn find<T: Transport + 'static>(live: &Live<T>, phones: Vec<String>) {
    let mut found: Vec<Profile> = Vec::new();
    let mut missing = Vec::new();
    for (at, typed) in phones.iter().enumerate() {
        let number = normalize_phone(typed).filter(|_| at < MAX_PHONES);
        let person = match number {
            Some(number) => match live.api.call_api(&FindUser::new(number), &live.codec).await {
                Ok(p) => Some(p),
                Err(e) => {
                    log::warn!("phone lookup failed: {e}");
                    None
                }
            },
            None => None,
        };
        let Some(person) = person.filter(|p| !p.uid.as_str().is_empty()) else {
            missing.push(typed.clone());
            continue;
        };
        let id = person.uid.as_str().to_owned();
        let name = [&person.display_name, &person.zalo_name]
            .into_iter()
            .find(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| typed.clone());
        live.phone_found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone());
        if !found.iter().any(|p| p.user_id.as_str() == id) {
            found.push(Profile {
                user_id: UserId::new(id),
                display_name: name,
                avatar_url: Some(person.avatar).filter(|a| !a.is_empty()),
            });
        }
    }
    live.invite(InviteEvent::PhonesFound {
        asked: phones,
        found,
        missing,
    });
}

async fn to_groups<T: Transport + 'static>(live: &Live<T>, user: UserId, groups: Vec<ConvId>) {
    let raw: Vec<(ConvId, String)> = groups
        .into_iter()
        .filter_map(|c| {
            let (kind, id) = map::parse_conv(&c)?;
            let id = id.to_owned();
            (kind == ThreadKind::Group).then_some((c, id))
        })
        .collect();
    let call = InviteMulti::new(
        raw.iter().map(|(_, id)| id.clone()).collect(),
        user.as_str(),
    );
    match live.api.call_api(&call, &live.codec).await {
        Ok(result) => {
            let mut added = Vec::new();
            let mut refused = Vec::new();
            for (conv, id) in raw {
                match result.error_of(&id) {
                    Some(code) => refused.push(GroupRefusal {
                        conv,
                        problem: InviteProblem::from_code(code),
                    }),
                    None => added.push(conv),
                }
            }
            live.invite(InviteEvent::AddedToGroups {
                user,
                added,
                refused,
            });
        }
        Err(e) => live.invite(InviteEvent::Failed {
            reason: zalor_ui::i18n::tf("err.invitations", &[("e", &e.to_string())]),
        }),
    }
}
