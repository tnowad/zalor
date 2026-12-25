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

/// Searched keywords kept, and the switch that stops saving the history
/// (`str_search_global_ask_pause_search_history`). Local, like the recent searches.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SearchWords {
    /// Newest first.
    pub words: Vec<String>,
    /// Nothing new is saved while set.
    pub paused: bool,
    /// Searches the user chose to keep, newest first: words and typed filters. "Delete all"
    /// leaves them; signing out removes them with the rest.
    pub saved: Vec<String>,
}

/// Searches kept at most, and the longest one.
pub const MAX_SAVED_SEARCHES: usize = 20;
const MAX_SAVED_CHARS: usize = 300;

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

    /// The searched keywords and whether saving is paused.
    pub fn search_words(&self) -> &SearchWords {
        &self.search_words
    }

    /// The stored keywords arrived; what was searched before stays in front.
    pub(crate) fn search_words_read(&mut self, stored: SearchWords) {
        self.search_words.paused |= stored.paused;
        for word in stored.words {
            if !self.search_words.words.contains(&word) {
                self.search_words.words.push(word);
            }
        }
        self.search_words.words.truncate(MAX_RECENT_SEARCHES);
        for saved in stored.saved {
            if !self.search_words.saved.contains(&saved) {
                self.search_words.saved.push(saved);
            }
        }
        self.search_words.saved.truncate(MAX_SAVED_SEARCHES);
    }

    /// Keeps a search to run again.
    pub fn save_search(&mut self, text: &str) -> Option<Command> {
        self.account()?;
        let text = text.trim();
        if text.is_empty() || text.chars().count() > MAX_SAVED_CHARS {
            return None;
        }
        let saved = &mut self.search_words.saved;
        saved.retain(|s| s != text);
        saved.insert(0, text.to_owned());
        saved.truncate(MAX_SAVED_SEARCHES);
        Some(Command::SaveSearchWords(self.search_words.clone()))
    }

    /// Takes a search off the saved ones.
    pub fn remove_saved_search(&mut self, text: &str) -> Option<Command> {
        self.account()?;
        let before = self.search_words.saved.len();
        self.search_words.saved.retain(|s| s != text);
        (before != self.search_words.saved.len())
            .then(|| Command::SaveSearchWords(self.search_words.clone()))
    }

    /// Keeps the keyword of a search that led somewhere.
    pub fn add_search_word(&mut self, word: &str) -> Option<Command> {
        self.account()?;
        let word = word.trim();
        let history = &mut self.search_words;
        if word.is_empty() || history.paused || history.words.first().is_some_and(|w| w == word) {
            return None;
        }
        history.words.retain(|w| w != word);
        history.words.insert(0, word.to_owned());
        history.words.truncate(MAX_RECENT_SEARCHES);
        Some(Command::SaveSearchWords(history.clone()))
    }

    /// Stops or resumes saving the search history.
    pub fn pause_search_history(&mut self, paused: bool) -> Option<Command> {
        self.account()?;
        self.search_words.paused = paused;
        Some(Command::SaveSearchWords(self.search_words.clone()))
    }

    /// Forgets the keywords and the recent searches.
    pub fn clear_search_history(&mut self) -> Vec<Command> {
        if self.account().is_none() {
            return Vec::new();
        }
        self.search_words.words.clear();
        self.recent_searches.clear();
        vec![
            Command::SaveSearchWords(self.search_words.clone()),
            Command::SaveRecentSearches(Vec::new()),
        ]
    }

    /// Puts `conv` in front. Returns the command that stores the new list.
    pub fn add_recent_search(&mut self, conv: &ConvId) -> Option<Command> {
        self.account()?;
        if self.search_words.paused {
            return None;
        }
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

        assert!(s.add_search_word(" đà lạt ").is_some());
        assert_eq!(s.add_search_word("đà lạt"), None, "already first");
        s.add_search_word("huế");
        assert_eq!(s.search_words().words, ["huế", "đà lạt"]);
        s.pause_search_history(true);
        assert_eq!(s.add_search_word("vinh"), None);
        assert_eq!(s.add_recent_search(&id(3)), None);
        assert_eq!(s.clear_search_history().len(), 2);
        assert!(s.search_words().words.is_empty() && s.recent_searches().is_empty());
        assert!(s.search_words().paused);
        s.pause_search_history(false);
        s.add_recent_search(&id(24));
        s.add_recent_search(&id(10));
        s.add_recent_search(&id(24));

        // What is stored goes behind what was searched since.
        s.apply(ClientEvent::RecentSearchesLoaded(vec![id(0), id(24)]));
        assert_eq!(s.recent_searches()[0], id(24));
    }
}
