//! Privacy settings on the real client (`zalor_model::privacy`).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Load` | `setting/me` |
//! | `Set` | `setting/update` with `{key: value}` |
//!
//! Both are unverified (shapes from the PC bundle, `zalo_client::api::privacy`).

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::privacy::{GetPrivacySettings, SetPrivacySetting, privacy_values};
use zalor_model::{ClientEvent, PrivacyCommand, PrivacyEvent, PrivacyKey};

use super::Live;

/// What `setting/me` answered, as model values (names the page does not use are dropped).
pub(in crate::real) fn loaded(data: &serde_json::Map<String, serde_json::Value>) -> PrivacyEvent {
    PrivacyEvent::Loaded(
        privacy_values(data)
            .into_iter()
            .filter_map(|(name, value)| Some((PrivacyKey::from_wire(name)?, value)))
            .collect(),
    )
}

/// Runs one [`PrivacyCommand`] in its own task.
pub(in crate::real) fn command<T: Transport + 'static>(
    live: Arc<Live<T>>,
    command: PrivacyCommand,
) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: PrivacyCommand) {
    let event = match command {
        PrivacyCommand::Load => match live.api.call_api(&GetPrivacySettings, &live.codec).await {
            Ok(data) => loaded(&data),
            Err(e) => {
                log::warn!("cannot load the privacy settings: {e}");
                PrivacyEvent::LoadFailed(zalor_ui::i18n::tf(
                    "err.privacy_load",
                    &[("e", &e.to_string())],
                ))
            }
        },
        PrivacyCommand::Set { key, value } => {
            let call = SetPrivacySetting {
                key: key.wire().to_owned(),
                value,
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => PrivacyEvent::Updated { key, value },
                Err(e) => {
                    log::warn!("cannot change {}: {e}", key.wire());
                    PrivacyEvent::UpdateFailed {
                        key,
                        reason: zalor_ui::i18n::tf("err.privacy_save", &[("e", &e.to_string())]),
                    }
                }
            }
        }
    };
    live.emit(ClientEvent::Privacy(event));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_answer_maps_to_known_keys() {
        let data = json!({"display_seen_status": 0, "view_birthday": 2, "zzz": 1});
        let event = loaded(data.as_object().unwrap());
        assert_eq!(
            event,
            PrivacyEvent::Loaded(vec![
                (PrivacyKey::ViewBirthday, 2),
                (PrivacyKey::DisplaySeenStatus, 0),
            ])
        );
    }
}
