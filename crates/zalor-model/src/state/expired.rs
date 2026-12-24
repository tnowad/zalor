//! Media the server no longer has: Zalo keeps files for a while only, and a download that
//! answers 404 or 410 makes the message show as unavailable instead of failing again and again.

use super::State;

/// Whether the failure `reason` of a fetch says the server no longer has the content (the HTTP
/// statuses 404 and 410, or the app's wording for them).
pub fn is_gone(reason: &str) -> bool {
    ["HTTP 404", "HTTP 410", "no longer on Zalo's server"]
        .iter()
        .any(|m| reason.contains(m))
}

impl State {
    /// Notes that a fetch of `url` failed with `reason`.
    pub(super) fn note_gone(&mut self, url: &str, reason: &str) {
        if is_gone(reason) {
            self.expired.insert(url.to_owned());
        }
    }

    /// Whether `url` turned out to be gone from the server.
    pub fn is_expired(&self, url: &str) -> bool {
        self.expired.contains(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::ClientEvent;

    #[test]
    fn only_a_gone_answer_marks_a_url() {
        let mut s = State::default();
        for (url, reason) in [("a", "HTTP 404"), ("b", "HTTP 500"), ("c", "timed out")] {
            s.apply(ClientEvent::MediaFailed {
                url: url.into(),
                reason: reason.into(),
            });
        }
        s.apply(ClientEvent::FileFailed {
            url: "f".into(),
            reason: "the file is no longer on Zalo's server".into(),
        });
        assert!(s.is_expired("a") && s.is_expired("f"));
        assert!(!s.is_expired("b") && !s.is_expired("c"));
    }
}
