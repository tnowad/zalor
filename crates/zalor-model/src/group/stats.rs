//! The "Community analyzer" (`group/analyse`): per-day counts and this week against the week
//! before, as the official client summarises them.

/// One day of a community's activity.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct DayStats {
    /// Milliseconds since the epoch.
    pub time: i64,
    pub text: u64,
    pub photo: u64,
    pub sticker: u64,
    pub file: u64,
    pub total: u64,
    pub active_users: u64,
    pub new_users: u64,
    pub left_users: u64,
}

zalo_redact::redacted_debug!(struct DayStats { time, text, photo, sticker, file, total, active_users, new_users, left_users });

/// One summary card: the daily average of the current week, and how the week's sum compares
/// with the whole week before, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Figure {
    pub recent: u64,
    pub growth: i64,
}

/// The five cards.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub left: Figure,
    pub new: Figure,
    pub messages_per_user: Figure,
    pub active: Figure,
    pub messages: Figure,
}

zalo_redact::redacted_debug!(
    struct Summary {}
);

const DAY: i64 = 86_400_000;
/// Zalo's days are Vietnamese ones.
const ZONE: i64 = 7 * 3_600_000;

/// The day number of `time` and how far into its week (Monday = 0) it is.
fn day_of(time: i64) -> (i64, i64) {
    let day = (time + ZONE).div_euclid(DAY);
    // Day 0 (1970-01-01) was a Thursday.
    (day, (day + 3).rem_euclid(7))
}

fn figure(current: u64, previous: u64, days: u64) -> Figure {
    let growth = if previous == 0 {
        0
    } else {
        let diff = i128::from(current) - i128::from(previous);
        // Rounded up, as the official client does.
        i64::try_from((100 * diff + i128::from(previous) - 1).div_euclid(i128::from(previous)))
            .unwrap_or(i64::MAX)
    };
    Figure {
        recent: current.div_ceil(days.max(1)),
        growth,
    }
}

/// The current week is the one of the newest day.
pub fn summarize(days: &[DayStats]) -> Summary {
    let Some(newest) = days.iter().map(|d| d.time).max() else {
        return Summary::default();
    };
    let (last, weekday) = day_of(newest);
    let monday = last - weekday;
    let sum = |from: i64, to: i64, value: &dyn Fn(&DayStats) -> u64| -> u64 {
        days.iter()
            .filter(|d| (from..=to).contains(&day_of(d.time).0))
            .map(value)
            .sum()
    };
    let elapsed = u64::try_from(weekday + 1).unwrap_or(1);
    let of = |value: &dyn Fn(&DayStats) -> u64| {
        figure(
            sum(monday, last, value),
            sum(monday - 7, monday - 1, value),
            elapsed,
        )
    };
    Summary {
        left: of(&|d| d.left_users),
        new: of(&|d| d.new_users),
        messages_per_user: of(&|d| d.total.checked_div(d.active_users).unwrap_or(0)),
        active: of(&|d| d.active_users),
        messages: of(&|d| d.total),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_week_against_the_last() {
        // 2026-12-21 is a Monday.
        let monday = 1_797_786_000_000;
        assert_eq!(day_of(monday).1, 0);
        let day = |n: i64, total: u64| DayStats {
            time: monday + n * DAY,
            total,
            active_users: 2,
            ..DayStats::default()
        };
        let s = summarize(&[day(-7, 100), day(-1, 100), day(0, 30), day(1, 30)]);
        assert_eq!(
            s.messages,
            Figure {
                recent: 30,
                growth: -70
            }
        );
        assert_eq!(s.messages_per_user.recent, 15);
        assert_eq!(s.left, Figure::default());
        assert_eq!(summarize(&[]), Summary::default());
    }
}
