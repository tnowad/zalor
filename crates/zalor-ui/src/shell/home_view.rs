//! What a phone's home screen may show of the chats: the widget's unread ones and the recent
//! ones offered as shortcuts and share targets. Names leave the app only here, so the rules are
//! one: never a hidden chat, nothing until the hidden ones are known, and no names at all while
//! the account has an app passcode (the launcher does not ask for it).

use zalor_model::{ConvId, State};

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Home {
    pub signed_in: bool,
    pub locked: bool,
    /// The hidden chats are not known yet: what was shown before stays.
    pub pending: bool,
    /// Unread messages, muted and hidden chats left out.
    pub total: u32,
    pub unread: Vec<HomeChat>,
    pub recent: Vec<HomeChat>,
}

/// `passcode`: the signed-in account has an app passcode.
pub fn home(state: &State, mutes: &MuteList, now_ms: i64, passcode: bool) -> Home {
    if state.account().is_none() {
        return Home::default();
    }
    let mut home = Home {
        signed_in: true,
        locked: passcode,
        ..Home::default()
    };
    if !state.hidden_known() {
        // A passcode takes the names away whatever else is known.
        home.pending = !passcode;
        return home;
    }
    let mut unread = Vec::new();
    let mut recent = Vec::new();
    for c in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
        let chat = || HomeChat {
            conv: c.id.clone(),
            name: c.name.clone(),
            unread: c.unread,
            avatar_url: c.avatar_url.clone().filter(|u| !u.is_empty()),
        };
        let quiet = mutes.is_muted(c.id.as_str(), now_ms) && !state.has_mention(&c.id);
        if c.unread > 0 && !quiet {
            home.total = home.total.saturating_add(c.unread);
            unread.push((c.last_activity, chat()));
        }
        recent.push((c.last_activity, chat()));
    }
    if !passcode {
        for (list, out) in [(unread, &mut home.unread), (recent, &mut home.recent)] {
            let mut list = list;
            list.sort_by_key(|c| std::cmp::Reverse(c.0));
            out.extend(list.into_iter().map(|(_, c)| c).take(HOME_CHATS));
        }
    }
    home
}

#[cfg(test)]
mod tests;
