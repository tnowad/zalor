//! Asks the server about maintenance ([`zalo_client::api::maintenance`], unverified): shortly
//! after sign-in, then hourly, or every minute while it is under way.

use std::sync::Arc;
use std::time::Duration;

use zalo_client::Transport;
use zalo_client::api::maintenance::{CheckMaintenance, UNDER_MAINTENANCE};
use zalo_client::login::qr::ServerHints;
use zalor_model::maintenance::Maintenance;
use zalor_model::{ClientEvent, Timestamp};

use super::Live;

const FIRST: Duration = Duration::from_secs(30);
const HOURLY: Duration = Duration::from_secs(3600);
const SOON: Duration = Duration::from_secs(60);

/// What an answer means; `None` when it says nothing (a failed request).
fn read(
    answer: zalo_client::Result<Option<zalo_client::api::maintenance::MaintenanceWindow>>,
) -> Option<Maintenance> {
    match answer {
        Ok(window) => {
            let window = window.unwrap_or_default();
            Some(Maintenance {
                start_ms: window.start_time,
                end_ms: window.end_time,
                underway: false,
            })
        }
        Err(zalo_client::Error::Api { code, data, .. }) if code.code() == UNDER_MAINTENANCE => {
            // The window may come with the refusal.
            let window: zalo_client::api::maintenance::MaintenanceWindow = data
                .and_then(|d| serde_json::from_value(d).ok())
                .unwrap_or_default();
            Some(Maintenance {
                start_ms: window.start_time,
                end_ms: window.end_time,
                underway: true,
            })
        }
        Err(e) => {
            log::debug!("cannot check for maintenance: {e}");
            None
        }
    }
}

/// Runs until the session's [`Live`] is dropped.
pub(in crate::real) fn start<T: Transport + 'static>(live: &Arc<Live<T>>, hints: ServerHints) {
    let live = Arc::downgrade(live);
    tokio::spawn(async move {
        let mut wait = FIRST;
        loop {
            tokio::time::sleep(wait).await;
            let Some(live) = live.upgrade() else { return };
            let call = CheckMaintenance {
                bkt: hints.bkt,
                spt_mtn: hints.sp_mtn,
            };
            let state = read(live.api.call_api(&call, &live.codec).await);
            wait = HOURLY;
            if let Some(state) = state {
                if state
                    .phase(Timestamp::from_millis(super::map::now().millis()))
                    .is_some()
                {
                    wait = SOON;
                }
                live.emit(ClientEvent::Maintenance(state));
            }
        }
    });
}
