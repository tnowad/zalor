//! The "Sync recent messages" suggestion (PC's "Sync suggestion"): shown until this computer
//! has synced from the phone for the signed-in account, or the user closes it. The Settings
//! switch turns it off for good.

use egui::Ui;
use zalor_model::{ConnectionState, State, SyncPhase};

use crate::app_prefs::AppPrefs;

/// The account to suggest a sync to, when the suggestion is due.
fn account_due<'a>(state: &'a State, prefs: &AppPrefs) -> Option<&'a str> {
    let id = state.account()?.user_id.as_str();
    (prefs.sync_suggest
        && !prefs.sync_handled.contains(id)
        && !state.session_expired()
        && state.connection() == ConnectionState::Online
        && state.sync_status().is_none()
        && state.conversations().len() > 0)
        .then_some(id)
}

/// Whether to draw the suggestion.
pub(crate) fn due(state: &State, prefs: &AppPrefs) -> bool {
    account_due(state, prefs).is_some()
}

/// Remembers that the account needs no suggestion: it closed it.
pub(crate) fn dismiss(state: &State, prefs: &mut AppPrefs) {
    if let Some(account) = state.account() {
        handled(prefs, account.user_id.as_str());
    }
}

/// Remembers a finished sync.
pub(crate) fn record(state: &State, prefs: &mut AppPrefs) {
    if state
        .sync_status()
        .is_some_and(|s| s.phase == SyncPhase::Done)
        && let Some(account) = state.account()
    {
        handled(prefs, account.user_id.as_str());
    }
}

fn handled(prefs: &mut AppPrefs, id: &str) {
    if !prefs.sync_handled.contains(id) {
        std::sync::Arc::make_mut(&mut prefs.sync_handled).insert(id.to_owned());
    }
}

/// Draws the suggestion when due. Returns what the user clicked.
pub(crate) fn show(
    ui: &mut Ui,
    state: &State,
    prefs: &AppPrefs,
) -> Option<crate::banners::BannerAction> {
    due(state, prefs)
        .then(|| crate::banners::sync_suggestion(ui))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, ConvId, Conversation, ConversationKind, UserId};

    fn signed_in() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("u1"),
            display_name: "An".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("u:2"),
            ConversationKind::Direct {
                peer: UserId::new("u2"),
            },
            "Binh",
        )]));
        s.apply(ClientEvent::Connection(ConnectionState::Online));
        s
    }

    #[test]
    fn suggested_until_synced_or_closed_or_turned_off() {
        let state = signed_in();
        let mut prefs = AppPrefs::default();
        assert!(due(&state, &prefs));
        prefs.sync_suggest = false;
        assert!(!due(&state, &prefs));
        prefs.sync_suggest = true;
        dismiss(&state, &mut prefs);
        assert!(!due(&state, &prefs));
        assert!(!due(&State::new(), &AppPrefs::default()));
    }

    #[test]
    fn a_finished_sync_is_remembered() {
        let mut state = signed_in();
        let mut prefs = AppPrefs::default();
        record(&state, &mut prefs);
        assert!(prefs.sync_handled.is_empty());
        state.apply(ClientEvent::SyncProgress(zalor_model::SyncStatus {
            phase: SyncPhase::Done,
            text: "Done".into(),
        }));
        record(&state, &mut prefs);
        assert!(prefs.sync_handled.contains("u1"));
    }
}
