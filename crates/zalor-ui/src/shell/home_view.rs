//! What a phone's home screen may show of the chats: the widget's unread ones and the recent
//! ones offered as shortcuts and share targets. Names leave the app only here, so the rules are
//! one: never a hidden chat, nothing until the hidden ones are known, and no names at all while
//! the account has an app passcode (the launcher does not ask for it).

use zalor_model::{ConvId, Session, State};

use crate::mute::MuteList;

/// How many unread chats the widget lists, and how many recent ones are offered.
pub const HOME_CHATS: usize = 4;

#[derive(Clone, PartialEq, Eq)]
pub struct HomeChat {
    pub conv: ConvId,
    pub name: String,
    pub unread: u32,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct HomeChat { conv, unread });

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Home {
    pub signed_in: bool,
    /// Whose chats these are: another account's must not stay with the launcher.
    pub account: String,
    /// The hidden chats: a shortcut or notification one had before it was hidden goes.
    pub hidden: Vec<ConvId>,
    pub locked: bool,
    /// The session or the hidden chats are not known yet: what was shown before stays. A
    /// sign-out is told apart by the caller, who saw someone signed in before.
    pub pending: bool,
    /// Unread messages, muted, hidden, archived and snoozed chats left out.
    pub total: u32,
    pub unread: Vec<HomeChat>,
    pub recent: Vec<HomeChat>,
}

zalo_redact::redacted_debug!(
    struct Home { signed_in, locked, pending, total, unread, recent }
);

/// `passcode`: the signed-in account has an app passcode.
pub fn home(state: &State, mutes: &MuteList, now_ms: i64, passcode: bool) -> Home {
    let Some(account) = state.account() else {
        return Home {
            // Not a sign-out: the stored session is not restored yet.
            pending: matches!(state.session(), Session::SignedOut),
            ..Home::default()
        };
    };
    let mut home = Home {
        signed_in: true,
        account: account.user_id.as_str().to_owned(),
        locked: passcode,
        ..Home::default()
    };
    if !state.hidden_known() {
        // A passcode takes the names away whatever else is known.
        home.pending = !passcode;
        return home;
    }
    home.hidden = state
        .conversations()
        .filter(|c| state.is_hidden(&c.id))
        .map(|c| c.id.clone())
        .collect();
    let mut unread = Vec::new();
    let mut recent = Vec::new();
    for c in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
        let quiet = mutes.is_muted(c.id.as_str(), now_ms) && !state.has_mention(&c.id);
        if c.unread > 0 && !quiet && state.counts_unread(&c.id) {
            home.total = home.total.saturating_add(c.unread);
            unread.push(c);
        }
        recent.push(c);
    }
    if !passcode {
        for (list, out) in [(unread, &mut home.unread), (recent, &mut home.recent)] {
            let mut list = list;
            list.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
            // Only those shown are copied: there may be thousands.
            out.extend(list.into_iter().take(HOME_CHATS).map(|c| HomeChat {
                conv: c.id.clone(),
                name: c.name.clone(),
                unread: c.unread,
                avatar_url: c.avatar_url.clone().filter(|u| !u.is_empty()),
            }));
        }
    }
    home
}

/// The chats of `now` hidden since `before` was given: their shortcut, notification and bubble
/// are to go. All of them when nothing was given yet.
#[must_use]
pub fn newly_hidden<'a>(before: Option<&Home>, now: &'a Home) -> Vec<&'a str> {
    now.hidden
        .iter()
        .filter(|conv| before.is_none_or(|b| !b.hidden.contains(conv)))
        .map(ConvId::as_str)
        .collect()
}

#[cfg(test)]
mod tests;
