//! Which chats get a chat head over other apps (Android): a small round button that opens the
//! chat. The platform draws the heads; which chats have one, and when they go, is decided here.
//!
//! No head is shown with an app passcode, for a hidden chat or before the hidden chats are
//! known. Signing out or switching the account forgets them all.

use std::sync::OnceLock;

use zalor_model::{ConvId, Session, State};

use crate::mute::MuteList;

mod ui;

pub(crate) use ui::{float_row, settings_rows};

#[cfg(test)]
mod tests;

/// More than this and the oldest goes, but never the opened one.
pub const MAX_HEADS: usize = 3;

/// One head.
#[derive(Clone, PartialEq, Eq)]
pub struct Head {
    pub conv: ConvId,
    pub name: String,
    /// The badge: none for a muted chat without a mention.
    pub unread: u32,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct Head { conv, unread });

/// What the phone says about heads now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct Gate {
    /// "Chat heads over other apps" is on.
    pub enabled: bool,
    /// "Display over other apps" is allowed.
    pub permitted: bool,
    /// Heads also come for new messages of direct chats, not only for those floated by hand.
    pub direct: bool,
    /// The account has an app passcode.
    pub passcode: bool,
}

impl Gate {
    fn wanted(self) -> bool {
        self.enabled && !self.passcode
    }
}

/// The chats that have a head, the oldest first, and whose they are.
#[derive(Default)]
pub struct Heads {
    account: Option<String>,
    chats: Vec<ConvId>,
    /// The chat of the opened head, which a new one never pushes out.
    opened: Option<ConvId>,
}

impl Heads {
    /// The head of `conv` is open, or with `None` none is.
    pub fn set_opened(&mut self, conv: Option<ConvId>) {
        self.opened = conv;
    }

    pub fn clear(&mut self) {
        self.chats.clear();
    }

    /// The user closed the head.
    pub fn dismiss(&mut self, conv: &ConvId) {
        self.chats.retain(|c| c != conv);
    }

    /// "Float as chat head" on a chat.
    pub fn float(&mut self, state: &State, conv: &ConvId, gate: Gate) {
        self.follow(state, gate);
        if gate.wanted() && may_float(state, conv) {
            self.put(conv);
        }
    }

    /// A message the user is notified of arrived in `conv`. A chat that already has a head
    /// counts as the newest again.
    pub fn arrived(&mut self, state: &State, conv: &ConvId, gate: Gate) {
        self.follow(state, gate);
        if !gate.wanted() || !gate.permitted || !may_float(state, conv) {
            return;
        }
        let direct = gate.direct && state.conversation(conv).is_some_and(|c| !c.is_group());
        if direct || self.chats.contains(conv) {
            self.put(conv);
        }
    }

    /// The heads to show now. Without the permission none are, but which chats have one is
    /// kept for when it is given.
    pub fn shown(&mut self, state: &State, mutes: &MuteList, now_ms: i64, gate: Gate) -> Vec<Head> {
        self.follow(state, gate);
        if !gate.permitted || !state.hidden_known() {
            return Vec::new();
        }
        self.chats.retain(|conv| !state.is_hidden(conv));
        self.chats
            .iter()
            .filter_map(|conv| state.conversation(conv))
            .map(|c| {
                let quiet = mutes.is_muted(c.id.as_str(), now_ms) && !state.has_mention(&c.id);
                Head {
                    conv: c.id.clone(),
                    name: c.name.clone(),
                    unread: if quiet || !state.counts_unread(&c.id) {
                        0
                    } else {
                        c.unread
                    },
                    avatar_url: c.avatar_url.clone().filter(|u| !u.is_empty()),
                }
            })
            .collect()
    }

    /// Forgets the heads of an account that left, and all of them once they are not wanted.
    fn follow(&mut self, state: &State, gate: Gate) {
        let account = match state.session() {
            Session::SignedIn(a) if !state.session_expired() => Some(a.user_id.as_str()),
            _ => None,
        };
        if account != self.account.as_deref() {
            self.chats.clear();
            self.account = account.map(str::to_owned);
        }
        if account.is_none() || state.switching_accounts() || !gate.wanted() {
            self.chats.clear();
        }
    }

    fn put(&mut self, conv: &ConvId) {
        self.dismiss(conv);
        self.chats.push(conv.clone());
        if self.chats.len() > MAX_HEADS {
            let opened = self.opened.as_ref();
            if let Some(oldest) = self.chats.iter().position(|c| Some(c) != opened) {
                self.chats.remove(oldest);
            }
        }
    }
}

/// Whether `conv` may have a head at all.
pub fn may_float(state: &State, conv: &ConvId) -> bool {
    state.account().is_some()
        && !state.switching_accounts()
        && state.hidden_known()
        && !state.is_hidden(conv)
        && state.conversation(conv).is_some()
}

/// The phone's side of the settings and the menu entry.
#[derive(Clone, Copy, Debug)]
pub struct Handling {
    /// `None` where the phone has no chat heads.
    pub status: fn() -> Option<Status>,
    pub set_enabled: fn(bool),
    pub set_direct: fn(bool),
    /// Whether an opened head closes when the screen goes off.
    pub set_collapse: fn(bool),
    /// The system's screen for "Display over other apps".
    pub allow: fn(),
    /// zalor's page in the system settings, where restricted settings are allowed.
    pub app_info: fn(),
    /// Gives `conv` a head.
    pub float: fn(&ConvId),
}

/// What the settings show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub gate: Gate,
    /// Android may refuse the permission to an app installed from a file until the user
    /// allows restricted settings.
    pub restricted_help: bool,
    pub collapse_on_screen_off: bool,
}

static HANDLING: OnceLock<Handling> = OnceLock::new();

/// Installs the phone's side; later calls are ignored.
pub fn set_handling(handling: Handling) {
    let _ = HANDLING.set(handling);
}

fn handling() -> Option<&'static Handling> {
    HANDLING.get()
}
