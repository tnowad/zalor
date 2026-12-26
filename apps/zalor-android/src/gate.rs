//! Whether zalor may start itself with no window: after Android ended the process, after a
//! reboot, or for a button pressed with nothing running. Rules only, kept in a small file that
//! is read before anything connects; tests/gate.rs runs them on any host.

/// Headless starts allowed within [`WINDOW_SECS`], so that a crash at start does not loop.
pub const MOST_STARTS: usize = 3;
pub const WINDOW_SECS: u64 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// Android restarted the service of a process it had ended.
    Restart,
    /// The phone started.
    Boot,
    /// A button of a notification, a tile or a widget.
    Wake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The user disconnected or quit, and has not opened zalor since.
    Disconnected,
    /// The session ended or was taken over: connecting again is the user's choice.
    Stopped,
    DeliveryOff,
    /// "Start after restart" is off.
    NotAtBoot,
    TooOften,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "separate facts, each written by itself"
)]
pub struct Gate {
    pub disconnected: bool,
    pub stopped: bool,
    /// The "keep receiving in the background" setting.
    pub delivery: bool,
    /// The "start after restart" setting.
    pub at_boot: bool,
    /// When the recent headless starts were, in Unix seconds.
    pub starts: Vec<u64>,
}

impl Gate {
    pub fn allows(&self, cause: Cause, now: u64) -> Result<(), Refused> {
        if self.disconnected {
            Err(Refused::Disconnected)
        } else if self.stopped {
            Err(Refused::Stopped)
        } else if !self.delivery {
            Err(Refused::DeliveryOff)
        } else if cause == Cause::Boot && !self.at_boot {
            Err(Refused::NotAtBoot)
        } else if self.recent(now).count() >= MOST_STARTS {
            Err(Refused::TooOften)
        } else {
            Ok(())
        }
    }

    /// Call before the start itself, so that one that crashes counts.
    pub fn record(&mut self, now: u64) {
        let kept: Vec<u64> = self.recent(now).collect();
        self.starts = kept;
        self.starts.push(now);
    }

    /// The user opened zalor: that is the reconnect they were asked for.
    pub fn opened(&mut self) {
        self.disconnected = false;
        self.stopped = false;
        self.starts.clear();
    }

    /// A clock set back counts a start as recent only while it is near.
    fn recent(&self, now: u64) -> impl Iterator<Item = u64> + '_ {
        self.starts
            .iter()
            .copied()
            .filter(move |start| now.abs_diff(*start) < WINDOW_SECS)
    }

    /// `None` for what [`Gate::text`] did not write: nothing starts from a damaged file.
    pub fn parse(text: &str) -> Option<Self> {
        let mut gate = Self::default();
        let mut seen = 0;
        for line in text.lines() {
            let (key, value) = line.split_once('=')?;
            let flag = || match value {
                "0" => Some(false),
                "1" => Some(true),
                _ => None,
            };
            match key {
                "disconnected" => gate.disconnected = flag()?,
                "stopped" => gate.stopped = flag()?,
                "delivery" => gate.delivery = flag()?,
                "at_boot" => gate.at_boot = flag()?,
                "starts" => {
                    for start in value.split(',').filter(|s| !s.is_empty()) {
                        gate.starts.push(start.parse().ok()?);
                    }
                }
                _ => return None,
            }
            seen += 1;
        }
        (seen == 5).then_some(gate)
    }

    pub fn text(&self) -> String {
        let flag = u8::from;
        let starts: Vec<String> = self.starts.iter().map(u64::to_string).collect();
        format!(
            "disconnected={}\nstopped={}\ndelivery={}\nat_boot={}\nstarts={}\n",
            flag(self.disconnected),
            flag(self.stopped),
            flag(self.delivery),
            flag(self.at_boot),
            starts.join(",")
        )
    }
}
