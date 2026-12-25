//! The place a user was at, for the system to hand back after it ended the app behind their
//! back (Android's saved instance state): the account, the open chat and where its log was
//! scrolled. Ids and a number; a hidden chat is never in it.

use std::sync::{Mutex, PoisonError};

static SAVED: Mutex<String> = Mutex::new(String::new());
static ASKED: Mutex<Option<String>> = Mutex::new(None);

/// Longer than any place [`Place::write`] makes.
const LONGEST: usize = 512;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub account: String,
    pub conv: String,
    /// The server id of the message the log was held at and how far below its top; `None` at
    /// the newest message.
    pub at: Option<(String, f32)>,
}

impl Place {
    pub(crate) fn write(&self) -> String {
        let (message, delta) = self.at.clone().unwrap_or_default();
        format!("{}\n{}\n{message}\n{delta}", self.account, self.conv)
    }

    pub(crate) fn read(text: &str) -> Option<Self> {
        if text.len() > LONGEST {
            return None;
        }
        let mut lines = text.split('\n');
        let account = lines.next().filter(|s| !s.is_empty())?;
        let conv = lines.next().filter(|s| !s.is_empty())?;
        let message = lines.next()?;
        let delta: f32 = lines.next()?.parse().ok().filter(|d: &f32| d.is_finite())?;
        Some(Self {
            account: account.to_owned(),
            conv: conv.to_owned(),
            at: (!message.is_empty()).then(|| (message.to_owned(), delta)),
        })
    }
}

/// What the system is to keep; empty when there is nothing to come back to.
pub fn saved() -> String {
    SAVED.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn keep(place: Option<&Place>) {
    let text = place.map(Place::write).unwrap_or_default();
    *SAVED.lock().unwrap_or_else(PoisonError::into_inner) = text;
}

/// Hands back what [`saved`] gave before the system ended the app.
pub fn restore(text: String) {
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
}

/// What is waiting to be restored, once.
pub(crate) fn take() -> Option<Place> {
    let text = ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()?;
    Place::read(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_reads_back_and_nonsense_is_dropped() {
        let at = Place {
            account: "me".into(),
            conv: "u:42".into(),
            at: Some(("77".into(), 12.5)),
        };
        assert_eq!(Place::read(&at.write()), Some(at.clone()));
        let bottom = Place { at: None, ..at };
        assert_eq!(Place::read(&bottom.write()), Some(bottom));
        for bad in ["", "me", "me\n\n\n0", "me\nu\n7\nNaN", &"x\n".repeat(400)] {
            assert_eq!(Place::read(bad), None, "{bad:?}");
        }
    }
}
