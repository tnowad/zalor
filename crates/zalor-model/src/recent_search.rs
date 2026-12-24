//! "Recent searches": the conversations opened from the search results, newest first, as the
//! original keeps them (`addOrUpdateRecentSearchItem`: at most 20, one entry each). Local to
//! this computer, per account; the app persists them ([`crate::Command::SaveRecentSearches`],
//! [`crate::ClientEvent::RecentSearchesLoaded`]). The original can also sync them
//! (`/api/recentsearch/*`), which zalor does not.

use crate::event::Command;
use crate::ids::ConvId;
use crate::state::State;

/// Entries kept.
pub const MAX_RECENT_SEARCHES: usize = 20;

impl State {
    /// The recent searches, newest first.
    pub fn recent_searches(&self) -> &[ConvId] {
        &self.recent_searches
    }

    /// The stored list arrived; what was searched before it did stays in front.
    pub(crate) fn recent_searches_read(&mut self, stored: Vec<ConvId>) {
        for conv in stored {
            if !self.recent_searches.contains(&conv) {
                self.recent_searches.push(conv);
            }
        }
        self.recent_searches.truncate(MAX_RECENT_SEARCHES);
    }

    /// Puts `conv` in front. Returns the command that stores the new list.
    pub fn add_recent_search(&mut self, conv: &ConvId) -> Option<Command> {
        self.account()?;
        if self.recent_searches.first() == Some(conv) {
            return None;
        }
        self.recent_searches.retain(|c| c != conv);
        self.recent_searches.insert(0, conv.clone());
        self.recent_searches.truncate(MAX_RECENT_SEARCHES);
        Some(Command::SaveRecentSearches(self.recent_searches.clone()))
    }

    /// Takes `conv` off the list.
    pub fn remove_recent_search(&mut self, conv: &ConvId) -> Option<Command> {
        let before = self.recent_searches.len();
        self.recent_searches.retain(|c| c != conv);
        (before != self.recent_searches.len())
            .then(|| Command::SaveRecentSearches(self.recent_searches.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Account;
    use crate::event::ClientEvent;
    use crate::ids::UserId;

    #[test]
    fn newest_first_without_repeats_and_capped() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let id = |n: usize| ConvId::new(format!("u:{n}"));
        for n in 0..25 {
            assert!(s.add_recent_search(&id(n)).is_some());
        }
        assert_eq!(s.recent_searches().len(), MAX_RECENT_SEARCHES);
        assert_eq!(s.add_recent_search(&id(24)), None, "already first");
        s.add_recent_search(&id(10));
        assert_eq!(s.recent_searches()[..2], [id(10), id(24)]);
        assert!(s.remove_recent_search(&id(10)).is_some());
        assert_eq!(s.remove_recent_search(&id(10)), None);

        // What is stored goes behind what was searched since.
        s.apply(ClientEvent::RecentSearchesLoaded(vec![id(0), id(24)]));
        assert_eq!(s.recent_searches()[0], id(24));
    }
}
