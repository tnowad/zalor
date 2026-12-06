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

use std::time::{Duration, Instant, SystemTime};

use tokio::time::{Interval, MissedTickBehavior};
use zalo_realtime::{
    ConnectionStatus, RealtimeClient, RealtimeConfig, RealtimeEvent, ResumeDetector,
};
use zalor_model::{ClientEvent, ConnectionState, Timestamp};

use super::{Platform, Runner, map};

/// How often the resume check runs.
pub(super) const RESUME_CHECK: Duration = Duration::from_secs(5);
/// Wall-clock gap (beyond the monotonic time) that counts as a suspend.
const RESUME_GAP: Duration = Duration::from_secs(20);

/// What the runner keeps to restart the realtime client and to notice a resume.
pub(super) struct Link {
    config: RealtimeConfig,
    resume: ResumeDetector,
}

/// The resume check's timer.
pub(super) fn resume_timer() -> Interval {
    let mut i = tokio::time::interval(RESUME_CHECK);
    i.set_missed_tick_behavior(MissedTickBehavior::Delay);
    i
}

/// The model state for a realtime status; `now` dates a retry.
pub(super) fn model_state(status: &ConnectionStatus, now: Timestamp) -> ConnectionState {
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
    pub(super) fn start_realtime(&mut self, config: RealtimeConfig) {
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
            Err(e) => self.emit(ClientEvent::Error {
                message: format!("Realtime updates are unavailable: {e}"),
            }),
        }
    }

    /// [`zalor_model::Command::Reconnect`]: skip the wait, or start a new client when the last
    /// one stopped (taking the connection back from another session).
    pub(super) fn reconnect_now(&mut self) {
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
    pub(super) fn check_resume(&mut self) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let Some(gap) = link.resume.check(SystemTime::now(), Instant::now()) else {
            return;
        };
        log::info!("system resume detected ({}s asleep)", gap.as_secs());
        // A stopped client stays stopped: after a takeover, reconnecting would take the
        // connection back from the other session without being asked.
        if let Some(handle) = self.realtime.as_ref().filter(|h| !h.is_closed()) {
            handle.reconnect_now();
        }
    }

    /// Handles the lifecycle events (connecting, connected, disconnected, terminated). Returns
    /// `false` for every other event.
    pub(super) fn connection_event(&mut self, event: &RealtimeEvent) -> bool {
        let Some(status) = event.connection_status() else {
            return false;
        };
        if let RealtimeEvent::Terminated(reason) = event {
            self.realtime = None;
            // A running sync sees its controls end and stops.
            self.sync_controls = None;
            if let Some(text) = map::terminal_text(reason) {
                log::warn!("realtime ended: {text}");
                self.connection = ConnectionState::Offline;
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
