//! Planned server maintenance (PC's maintenance mode, `{maintenance}/api/chk`): a banner before
//! it, a popup in the last minute and a notice while it runs (`STR_BANNER_WARNING_MAINTENANCE_MODE`,
//! `STR_POPUP_WARNING_MAINTENANCE_MODE_*`).

use crate::ids::Timestamp;

/// What the server said. Times are Unix milliseconds; zero means "not given".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Maintenance {
    pub start_ms: i64,
    pub end_ms: i64,
    /// The server answered "under maintenance" (code 70), whatever the times say.
    pub underway: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaintenancePhase {
    /// Announced, not started.
    Scheduled { start_ms: i64, end_ms: i64 },
    /// Running; `end_ms` is zero when unknown.
    Underway { end_ms: i64 },
}

impl Maintenance {
    pub fn phase(&self, now: Timestamp) -> Option<MaintenancePhase> {
        let now = now.millis();
        let window = self.start_ms > 0 && self.end_ms > self.start_ms;
        if self.underway || (window && (self.start_ms..self.end_ms).contains(&now)) {
            let end_ms = if self.end_ms > now { self.end_ms } else { 0 };
            Some(MaintenancePhase::Underway { end_ms })
        } else if window && now < self.start_ms {
            Some(MaintenancePhase::Scheduled {
                start_ms: self.start_ms,
                end_ms: self.end_ms,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_follow_the_window() {
        let m = Maintenance {
            start_ms: 100,
            end_ms: 200,
            underway: false,
        };
        let at = |ms| m.phase(Timestamp::from_millis(ms));
        assert_eq!(
            at(50),
            Some(MaintenancePhase::Scheduled {
                start_ms: 100,
                end_ms: 200
            })
        );
        assert_eq!(at(150), Some(MaintenancePhase::Underway { end_ms: 200 }));
        assert_eq!(at(200), None);
        assert_eq!(
            Maintenance::default().phase(Timestamp::from_millis(5)),
            None
        );
        let down = Maintenance {
            underway: true,
            ..Maintenance::default()
        };
        assert_eq!(
            down.phase(Timestamp::from_millis(5)),
            Some(MaintenancePhase::Underway { end_ms: 0 })
        );
    }
}
