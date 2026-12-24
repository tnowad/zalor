//! A contact card to an encrypted chat, sent as PC forwards one (`docs/re/e2ee.md` §5.6): the
//! name, avatar, profile link and `{gUid, qrCodeUrl}`, all encrypted. **Unverified.**

use zalo_client::Transport;
use zalo_client::api::GetProfilesV2;
use zalo_client::api::e2ee::{EncryptUserIds, id_map};
use zalo_client::api::upload::Dest;
use zalo_e2ee::outgoing::Forward;
use zalor_model::MsgId;

use super::{Live, attach};

pub(in crate::real) async fn send<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    client_id: i64,
    contact: &str,
    qr_code_url: &str,
) -> Result<MsgId, String> {
    // The person goes by their global id, never by the uid this account knows them by.
    let call = EncryptUserIds {
        user_ids: vec![contact.to_owned()],
    };
    let ids = live
        .api
        .call_api(&call, &live.codec)
        .await
        .map_err(|e| format!("cannot look up the contact: {e}"))?;
    let global_id = id_map(&ids)
        .remove(contact)
        .ok_or("the server gave no global id for the contact")?;
    let profiles = live
        .api
        .call_api(&GetProfilesV2::for_uids(&[contact]), &live.codec)
        .await
        .map_err(|e| format!("cannot load the contact: {e}"))?;
    let profile = profiles.changed_profiles.get(contact);
    // Their own names only: a nickname this account gave them is private.
    let title = profile
        .and_then(|p| {
            [&p.display_name, &p.zalo_name]
                .into_iter()
                .find(|n| !n.is_empty())
                .cloned()
        })
        .ok_or("the contact's name is not known")?;
    let what = Forward::Contact {
        title,
        thumb: profile.map(|p| p.avatar.clone()).unwrap_or_default(),
        info: serde_json::json!({"gUid": global_id, "qrCodeUrl": qr_code_url}).to_string(),
        href: qr_code_url.to_owned(),
    };
    attach::send_forward(live, dest, client_id, what).await
}
