//! A value that says whether it may have changed, so that whoever copies it elsewhere compares
//! only then. Any way of writing to it goes through [`DerefMut`], which gives it a new mark:
//! there is no change to forget to report.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

/// Marks are unique in the process, so one never stands for two contents.
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default)]
pub(super) struct Revised<T> {
    value: T,
    /// 0 for what was never written to.
    rev: u64,
}

impl<T> Revised<T> {
    /// Equal marks, equal content.
    pub(super) fn rev(this: &Self) -> u64 {
        this.rev
    }
}

impl<T> Deref for Revised<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Revised<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.rev = NEXT.fetch_add(1, Ordering::Relaxed);
        &mut self.value
    }
}

#[cfg(test)]
mod tests {
    use crate::{Account, ClientEvent, Profile, State, UserId};

    #[test]
    fn the_profiles_mark_moves_with_the_profiles_only() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let profile = |name: &str| Profile {
            user_id: UserId::new("an"),
            display_name: name.into(),
            avatar_url: None,
        };
        let before = s.profiles_rev();
        s.apply(ClientEvent::ProfilesLoaded(vec![profile("An")]));
        let loaded = s.profiles_rev();
        assert_ne!(before, loaded);
        s.apply(ClientEvent::UnreadCleared {
            conv: crate::ConvId::new("u:an"),
        });
        assert_eq!(s.profiles_rev(), loaded);
        s.apply(ClientEvent::LoggedOut { reason: None });
        assert_ne!(s.profiles_rev(), loaded);
    }
}
