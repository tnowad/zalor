//! The signed-in account's realtime connection, as the UI sees it.
//!
//! `zalo-realtime` reconnects on its own (official schedule, endpoint rotation, queue resume from
//! the stored `lastId`s). This module maps its lifecycle events onto the model's
//! [`ConnectionState`], handles [`zalor_model::Command::Reconnect`] ("Reconnect now" skips the
//! wait; after the client stopped, e.g. another Zalo Web/PC session took the connection, it
//! starts a new one), and
//! watches for a system resume: the wall clock running ahead of the monotonic clock (which stops
//! while suspended) means the socket is probably dead, so it reconnects at once instead of waiting
//! for a ping to time out. See `docs/re/pc-network.md`, "Reconnect".

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

use tokio::time::{Interval, MissedTickBehavior};
use zalo_client::Transport;
use zalo_client::api::GetMe;
use zalo_client::realtime::session_verdict;
use zalo_realtime::{
    ConnectionStatus, QueueId, QueueStore, RealtimeClient, RealtimeConfig, RealtimeEvent,
    ResumeDetector, SessionCheck, SessionVerdict, TerminalReason,
};
use zalor_model::{ClientEvent, ConnectionState, Timestamp};

use super::{Live, Platform, Runner, map};
use crate::real::files::Fence;

/// How often the resume check runs.
pub(in crate::real) const RESUME_CHECK: Duration = Duration::from_secs(5);
/// Wall-clock gap (beyond the monotonic time) that counts as a suspend.
const RESUME_GAP: Duration = Duration::from_secs(20);

/// What the runner keeps to restart the realtime client and to notice a resume.
pub(in crate::real) struct Link {
    config: RealtimeConfig,
    resume: ResumeDetector,
}

/// What the realtime client asks after repeated authentication rejections: one authenticated
/// call (`me-v2`, the one the sign-in makes) on the account's own HTTP client. Holds the account
/// weakly, so a stopped session is not kept alive by a client that is still winding down.
pub(in crate::real) struct LiveCheck<T> {
    pub(in crate::real) live: Weak<Live<T>>,
}

impl<T: Transport + 'static> SessionCheck for LiveCheck<T> {
    fn check(&self) -> Pin<Box<dyn Future<Output = SessionVerdict> + Send + '_>> {
        Box::pin(async move {
            let Some(live) = self.live.upgrade() else {
                return SessionVerdict::Unknown;
            };
            session_verdict(&live.api.call_api_raw(&GetMe::default(), &live.codec).await)
        })
    }
}

/// The queue cursors of one sign-in: not saved once it has signed out. They are still saved
/// when the app is closing, so that what was saved last is not pulled again.
pub(super) struct FencedQueueStore {
    pub(super) store: Arc<dyn QueueStore>,
    pub(super) fence: Fence,
}

impl QueueStore for FencedQueueStore {
    fn last_id(&self, queue: QueueId) -> Option<String> {
        self.store.last_id(queue)
    }

    fn set_last_id(&self, queue: QueueId, last_id: &str) {
        self.fence
            .write_unless_signed_out(|| self.store.set_last_id(queue, last_id));
    }
}

/// The resume check's timer.
pub(in crate::real) fn resume_timer() -> Interval {
    let mut i = tokio::time::interval(RESUME_CHECK);
    i.set_missed_tick_behavior(MissedTickBehavior::Delay);
    i
}

/// The model state for a realtime status; `now` dates a retry.
pub(in crate::real) fn model_state(status: &ConnectionStatus, now: Timestamp) -> ConnectionState {
    match status {
        ConnectionStatus::Connected => ConnectionState::Online,
        ConnectionStatus::Reconnecting {
            next_in, attempt, ..
        } if !next_in.is_zero() => ConnectionState::Reconnecting {
            attempt: *attempt,
            retry_at: Timestamp::from_millis(
                now.millis()
                    .saturating_add(i64::try_from(next_in.as_millis()).unwrap_or(i64::MAX)),
            ),
        },
        // A requested reconnect starts at once.
        ConnectionStatus::Connecting { .. } | ConnectionStatus::Reconnecting { .. } => {
            ConnectionState::Connecting
        }
        ConnectionStatus::Disconnected { .. } | ConnectionStatus::TakenOver => {
            ConnectionState::Offline
        }
    }
}

impl<P: Platform> Runner<P> {
    /// Starts the realtime client on `config` (kept for [`Self::reconnect_now`]).
    pub(in crate::real) fn start_realtime(&mut self, config: RealtimeConfig) {
        match RealtimeClient::with_connector(config.clone(), self.platform.connector()) {
            Ok(client) => {
                let (handle, events) = client.into_parts();
                self.realtime = Some(handle);
                self.realtime_events = Some(events);
                self.link = Some(Link {
                    config,
                    resume: ResumeDetector::new(RESUME_GAP),
                });
                self.set_connection(ConnectionState::Connecting);
            }
            Err(e) => {
                self.set_connection(ConnectionState::Offline);
                self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::tf("err.realtime", &[("e", &e.to_string())]),
                });
            }
        }
    }

    /// [`zalor_model::Command::Reconnect`]: skip the wait, or start a new client when the last
    /// one stopped (taking the connection back from another session).
    pub(in crate::real) fn reconnect_now(&mut self) {
        if let Some(handle) = self.realtime.as_ref().filter(|h| !h.is_closed()) {
            log::info!("reconnecting now");
            handle.reconnect_now();
            return;
        }
        let Some(config) = self.link.as_ref().map(|l| l.config.clone()) else {
            log::info!("reconnect asked with no account signed in");
            return;
        };
        log::info!("starting a new realtime connection");
        self.start_realtime(config);
    }

    /// The resume check: reconnect at once when the system slept since the last check.
    pub(in crate::real) fn check_resume(&mut self) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let Some(gap) = link.resume.check(SystemTime::now(), Instant::now()) else {
            return;
        };
        log::info!("system resume detected ({}s asleep)", gap.as_secs());
        self.reconnect_running();
    }

    /// [`zalor_model::Command::NetworkChanged`]: the desktop says the machine woke up or the
    /// network came back (logind, the network portal or `NetworkManager`; see
    /// `crate::session` and `crate::network`). Sooner than the clock check above, and also
    /// covers a network that returns without a suspend.
    pub(in crate::real) fn network_changed(&mut self) {
        if self.link.is_none() {
            return;
        }
        log::info!("the network changed; reconnecting a running connection");
        // The clock check would otherwise fire a second reconnect for the same wake-up.
        if let Some(link) = self.link.as_mut() {
            let _ = link.resume.check(SystemTime::now(), Instant::now());
        }
        self.reconnect_running();
    }

    /// Reconnects the realtime client at once, unless it stopped. A stopped client stays
    /// stopped: after a takeover, reconnecting would take the connection back from the other
    /// session without being asked.
    fn reconnect_running(&self) {
        if let Some(handle) = self.realtime.as_ref().filter(|h| !h.is_closed()) {
            handle.reconnect_now();
        }
    }

    /// Handles the lifecycle events (connecting, connected, disconnected, terminated). Returns
    /// `false` for every other event.
    pub(in crate::real) fn connection_event(&mut self, event: &RealtimeEvent) -> bool {
        let Some(status) = event.connection_status() else {
            return false;
        };
        if matches!(
            event,
            RealtimeEvent::Terminated(TerminalReason::SessionExpired)
        ) {
            // Not a takeover and not a dropped connection: the account has to log in again.
            self.session_expired();
            return true;
        }
        if let RealtimeEvent::Terminated(reason) = event {
            self.realtime = None;
            // A running sync sees its controls end and stops.
            self.sync_controls = None;
            if let Some(text) = map::terminal_text(reason) {
                log::warn!("realtime ended: {text}");
                self.connection = ConnectionState::Offline;
                self.tell_outbox();
                self.emit(ClientEvent::Terminated { reason: text });
                return true;
            }
        }
        if let RealtimeEvent::Disconnected {
            reason, retry_in, ..
        } = event
        {
            log::info!("realtime disconnected ({reason:?}), retrying in {retry_in:?}");
        }
        self.set_connection(model_state(&status, map::now()));
        true
    }
}

#[cfg(test)]
mod tests {
    use zalo_realtime::{DisconnectReason, TerminalReason};

    use super::*;

    #[test]
    fn states_map_to_the_model() {
        let now = Timestamp::from_millis(10_000);
        let map = |s| model_state(&s, now);
        assert_eq!(
            map(ConnectionStatus::Connecting { attempt: 1 }),
            ConnectionState::Connecting
        );
        assert_eq!(map(ConnectionStatus::Connected), ConnectionState::Online);
        assert_eq!(
            map(ConnectionStatus::Reconnecting {
                attempt: 3,
                next_in: Duration::from_secs(5),
                reason: DisconnectReason::Eof,
            }),
            ConnectionState::Reconnecting {
                attempt: 3,
                retry_at: Timestamp::from_millis(15_000)
            }
        );
        assert_eq!(
            map(ConnectionStatus::Reconnecting {
                attempt: 0,
                next_in: Duration::ZERO,
                reason: DisconnectReason::Requested,
            }),
            ConnectionState::Connecting
        );
        assert_eq!(map(ConnectionStatus::TakenOver), ConnectionState::Offline);
        assert_eq!(
            map(ConnectionStatus::Disconnected {
                reason: TerminalReason::Shutdown
            }),
            ConnectionState::Offline
        );
    }
}
