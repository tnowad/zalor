//! How far a download of a chat's media or file has got (`docs/re/media-viewer-downloads.md`).
//!
//! Zalo PC keeps `downloadProgress` (a percent) and `progressInBytes` per file message and shows
//! them on the card; [`Transfer`] is the same pair for zalor, filled by
//! [`crate::ClientEvent::FileProgress`], [`crate::ClientEvent::MediaProgress`] and
//! [`crate::ClientEvent::VideoProgress`] and read through [`crate::State::transfer`].

/// Bytes received so far of a download, and how many there will be when the server said.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transfer {
    pub done: u64,
    pub total: Option<u64>,
}

impl Transfer {
    /// A transfer of `done` bytes out of `total` (when known; zero is "not known").
    pub fn new(done: u64, total: Option<u64>) -> Self {
        Self {
            done,
            total: total.filter(|t| *t > 0),
        }
    }

    /// 0.0 to 1.0, or `None` while the total is unknown.
    #[expect(clippy::cast_precision_loss, reason = "a fraction for a progress bar")]
    pub fn fraction(&self) -> Option<f32> {
        self.total
            .map(|t| (self.done as f64 / t as f64).clamp(0.0, 1.0) as f32)
    }

    /// 0 to 100, rounded down (the PC shows whole percents), or `None` while the total is
    /// unknown. 100 only once every byte is here.
    pub fn percent(&self) -> Option<u8> {
        let total = self.total?;
        let p = u128::from(self.done.min(total)) * 100 / u128::from(total);
        u8::try_from(p).ok()
    }
}

/// A size as the official client shows it: decimal units, two decimals ("36.49 KB", "3.19 MB").
#[expect(clippy::cast_precision_loss, reason = "a size shown to two decimals")]
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.2} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_and_fraction_follow_the_total() {
        let t = Transfer::new(512, Some(2048));
        assert_eq!(t.percent(), Some(25));
        assert_eq!(t.fraction(), Some(0.25));
        // Unknown or zero totals have no percent.
        assert_eq!(Transfer::new(10, None).percent(), None);
        assert_eq!(Transfer::new(10, Some(0)).fraction(), None);
        // More than the total (a wrong Content-Length) stops at 100.
        assert_eq!(Transfer::new(300, Some(200)).percent(), Some(100));
        assert_eq!(Transfer::new(300, Some(200)).fraction(), Some(1.0));
        // Whole percents round down, so 100 means done.
        assert_eq!(Transfer::new(999, Some(1000)).percent(), Some(99));
    }

    #[test]
    fn sizes_use_decimal_units() {
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(36_490), "36.49 KB");
        assert_eq!(human_size(3_190_000), "3.19 MB");
    }
}
