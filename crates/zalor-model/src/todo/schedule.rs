//! A task's reminder and repeat: the board's `schedule {startTime, repeat, endTime}` with the
//! repeat as the PC editor's cron text (`cronEncode`/`cronDecode`, bundle module `MeMr`).

/// How a task's reminder repeats, as far as the editor offers it (`STR_REPEAT_NONE`,
/// `STR_REPEAT_DAILY_3`, `STR_REPEAT_WEEKLY_3`, `STR_REPEAT_MONTHLY_3`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskRepeat {
    #[default]
    None,
    Daily,
    Weekly,
    Monthly,
}

/// The reminder of a task.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Schedule {
    /// The first reminder, Unix milliseconds.
    pub start: i64,
    /// The cron text, kept as the service holds it (a weekly-on-days rule set elsewhere
    /// survives an edit that does not touch the reminder).
    pub cron: String,
}

zalo_redact::redacted_debug!(struct Schedule { start });

impl Schedule {
    /// A reminder at `start`, whose local time of day is `hour`:`minute`.
    pub fn new(start: i64, hour: u32, minute: u32, repeat: TaskRepeat) -> Self {
        let cycle = match repeat {
            TaskRepeat::None => "",
            TaskRepeat::Daily => " | d 1",
            TaskRepeat::Weekly => " | w 1",
            TaskRepeat::Monthly => " | M 1",
        };
        Self {
            start,
            cron: format!("0 {minute} {hour} * * ? *{cycle}"),
        }
    }

    /// The repeat the cron text says (the letter after `|`).
    pub fn repeat(&self) -> TaskRepeat {
        match self
            .cron
            .split_once('|')
            .and_then(|(_, c)| c.split_whitespace().next())
        {
            Some("d") => TaskRepeat::Daily,
            Some("w") => TaskRepeat::Weekly,
            Some("M") => TaskRepeat::Monthly,
            _ => TaskRepeat::None,
        }
    }

    /// `endTime`: one second after the start for a reminder that does not repeat, else -1.
    pub fn end(&self) -> i64 {
        if self.repeat() == TaskRepeat::None {
            self.start.saturating_add(1000)
        } else {
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cron_text_round_trips_the_repeat() {
        for r in [
            TaskRepeat::None,
            TaskRepeat::Daily,
            TaskRepeat::Weekly,
            TaskRepeat::Monthly,
        ] {
            assert_eq!(Schedule::new(5000, 9, 30, r).repeat(), r);
        }
        let once = Schedule::new(5000, 9, 30, TaskRepeat::None);
        assert_eq!(once.cron, "0 30 9 * * ? *");
        assert_eq!(once.end(), 6000);
        assert_eq!(Schedule::new(5000, 9, 30, TaskRepeat::Daily).end(), -1);
    }
}
