//! What a phone's home screen may show of the chats: the widgets' chat list, the chats placed
//! on them or pinned, the recent ones offered as shortcuts and share targets, and the Quick
//! Settings tiles' counts. Names leave the app only here, so the rules are one: never a hidden
//! chat, nothing until the hidden ones are known, and no names, pictures, text or per-chat
//! counts while the account has an app passcode (the launcher does not ask for it).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use zalor_model::{ConnectionState, ConvId, Conversation, Session, State};

use crate::i18n::{t, tf};
use crate::mute::MuteList;
use crate::shell::{LaunchIntent, MessageNotice, NoticeKind};

mod ui;
pub use ui::{pin_rows, settings_rows};

/// How many recent chats are offered as shortcuts.
pub const HOME_CHATS: usize = 4;
/// How many chats the chat-list widget scrolls through, and its single-chat widget picks from.
pub const WIDGET_CHATS: usize = 25;
/// The longest line of message text a widget is given, in characters.
const TEXT_CHARS: usize = 80;

#[derive(Clone, PartialEq, Eq)]
pub struct HomeChat {
    pub conv: ConvId,
    pub name: String,
    /// The unread count shown beside the name: none for a muted chat without a mention.
    pub unread: u32,
    pub time_ms: i64,
    /// The last message, only where the user asked for text in widgets.
    pub text: Option<String>,
    pub avatar_url: Option<String>,
    /// The picture as the chat list draws it.
    pub face: crate::notify_faces::Avatar,
    pub group: bool,
}

zalo_redact::redacted_debug!(struct HomeChat { conv, unread });

#[derive(Clone, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts")]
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
    /// `total` is known: it is not while the hidden chats are not.
    pub counted: bool,
    pub connected: bool,
    /// Unread messages, muted, hidden, archived and snoozed chats left out.
    pub total: u32,
    /// The chat-list widget's rows.
    pub chats: Vec<HomeChat>,
    /// The shortcuts and share targets.
    pub recent: Vec<HomeChat>,
    /// Those of [`Ask::placed`] that may still be named.
    pub placed: Vec<HomeChat>,
}

zalo_redact::redacted_debug!(
    struct Home { signed_in, locked, pending, counted, connected, total, chats, recent, placed }
);

/// What the phone's side asks for beyond the defaults.
#[derive(Clone, Copy, Default)]
pub struct Ask<'a> {
    /// Chats on a single-chat widget or a pinned shortcut.
    pub placed: &'a [String],
    /// "Show message text in widgets".
    pub message_text: bool,
}

/// [`home_with`] with nothing asked for.
pub fn home(state: &State, mutes: &MuteList, now_ms: i64, passcode: bool) -> Home {
    home_with(state, mutes, now_ms, passcode, Ask::default())
}

/// `passcode`: the signed-in account has an app passcode.
pub fn home_with(
    state: &State,
    mutes: &MuteList,
    now_ms: i64,
    passcode: bool,
    ask: Ask<'_>,
) -> Home {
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
        connected: state.connection() == ConnectionState::Online,
        ..Home::default()
    };
    if !state.hidden_known() {
        // A passcode takes the names away whatever else is known.
        home.pending = !passcode;
        return home;
    }
    home.counted = true;
    home.hidden = state
        .conversations()
        .filter(|c| state.is_hidden(&c.id))
        .map(|c| c.id.clone())
        .collect();
    let quiet =
        |c: &Conversation| mutes.is_muted(c.id.as_str(), now_ms) && !state.has_mention(&c.id);
    let shown_unread = |c: &Conversation| {
        if quiet(c) || !state.counts_unread(&c.id) {
            0
        } else {
            c.unread
        }
    };
    let mut visible: Vec<&Conversation> = state
        .conversations()
        .filter(|c| !state.is_hidden(&c.id))
        .collect();
    for c in &visible {
        home.total = home.total.saturating_add(shown_unread(c));
    }
    if passcode {
        return home;
    }
    visible.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    // Only those shown are copied: there may be thousands.
    let chat = |c: &&Conversation, text: bool| HomeChat {
        conv: c.id.clone(),
        name: c.name.clone(),
        unread: shown_unread(c),
        time_ms: c.last_activity.millis(),
        text: text.then(|| preview(state, c)).flatten(),
        avatar_url: c.avatar_url.clone().filter(|u| !u.is_empty()),
        face: crate::notify_faces::Avatar::chat(c),
        group: c.is_group(),
    };
    home.chats = visible
        .iter()
        .filter(|c| !c.stranger && state.counts_unread(&c.id))
        .take(WIDGET_CHATS)
        .map(|c| chat(c, ask.message_text))
        .collect();
    home.recent = visible
        .iter()
        .take(HOME_CHATS)
        .map(|c| chat(c, false))
        .collect();
    home.placed = visible
        .iter()
        .filter(|c| ask.placed.iter().any(|p| p == c.id.as_str()))
        .map(|c| chat(c, false))
        .collect();
    home
}

/// The last message as one line; none for a chat whose messages disappear.
fn preview(state: &State, c: &Conversation) -> Option<String> {
    if state.conv_ttl(&c.id) != 0 {
        return None;
    }
    let last = c.last_message.as_ref()?;
    let mut line = crate::system_line::localize(&last.text);
    if c.is_group() && state.account().is_some_and(|me| me.user_id != last.sender) {
        line = format!("{}: {line}", state.display_name(&last.sender));
    }
    if let Some((at, _)) = line.char_indices().nth(TEXT_CHARS) {
        line.truncate(at);
        line.push('…');
    }
    Some(line).filter(|l| !l.is_empty())
}

/// The chat a pin from inside the app may name now.
pub fn pinnable(state: &State, conv: &ConvId, passcode: bool) -> Option<HomeChat> {
    if passcode || !state.hidden_known() || state.is_hidden(conv) {
        return None;
    }
    state.account()?;
    let c = state.conversation(conv)?;
    Some(HomeChat {
        conv: c.id.clone(),
        name: c.name.clone(),
        unread: 0,
        time_ms: 0,
        text: None,
        avatar_url: c.avatar_url.clone().filter(|u| !u.is_empty()),
        face: crate::notify_faces::Avatar::chat(c),
        group: c.is_group(),
    })
}

/// Whether `home` is to replace what the phone has, which is `shown_account`'s (empty: nobody's).
/// While the hidden chats are not known the last state stays, but never another account's: the
/// new one's, which names nothing yet, goes at once.
#[must_use]
pub fn replaces(home: &Home, shown_account: &str) -> bool {
    !home.pending || (home.signed_in && !shown_account.is_empty() && home.account != shown_account)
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

/// The line under the widget's title. A count that is not known is not shown as zero.
pub fn headline(home: &Home) -> String {
    if !home.signed_in {
        t("home.signed_out").to_owned()
    } else if !home.counted {
        t("home.open_to_refresh").to_owned()
    } else if home.total == 0 {
        t("home.none").to_owned()
    } else {
        tf("home.unread", &[("n", &home.total.to_string())])
    }
}

/// What a home screen shortcut asks of the signed-in app.
#[derive(Clone, PartialEq, Eq)]
pub enum Action {
    MyDocuments,
    /// The page that scans a QR code (Contacts, "find").
    ScanQr,
}

zalo_redact::redacted_debug!(
    enum Action {
        MyDocuments,
        ScanQr,
    }
);

/// The app's own shortcut links. Any app can send one to the launcher activity, so none does
/// more than open a place.
pub fn shortcut_link(link: &str) -> Option<LaunchIntent> {
    Some(match link {
        // Searching and starting a chat are one box.
        "zalor://new" | "zalor://search" => LaunchIntent::NewMessage,
        "zalor://documents" => LaunchIntent::Home(Action::MyDocuments),
        "zalor://scan" => LaunchIntent::Home(Action::ScanQr),
        _ => return None,
    })
}

// ---- giving the phone what it may show ----------------------------------------------------------

/// How long to wait after `refused` refusals in a row.
fn wait(refused: u32) -> Duration {
    Duration::from_secs(1 << refused.min(6))
}

/// What the phone has not confirmed: the system refuses to change pinned shortcuts too often, so
/// the same is given again until no name is left that should be gone. Nothing of it outlives the
/// process: a new one gives the whole state again, and the phone looks at what it has.
#[derive(Debug, Default)]
pub struct Unconfirmed {
    data: Option<String>,
    refused: u32,
    waiting: bool,
}

impl Unconfirmed {
    /// `data` was given and the phone answered `done`. True when whoever asks must start waiting
    /// to give it again.
    pub fn given(&mut self, data: &str, done: bool) -> bool {
        if done {
            self.data = None;
            self.refused = 0;
            return false;
        }
        self.data = Some(data.to_owned());
        self.refused = self.refused.saturating_add(1);
        !std::mem::replace(&mut self.waiting, true)
    }

    pub fn is_pending(&self) -> bool {
        self.data.is_some()
    }

    /// How long to wait and what to give then; `None` ends the waiting.
    pub fn to_give(&mut self) -> Option<(Duration, String)> {
        let next = self.data.clone().map(|data| (wait(self.refused), data));
        self.waiting = next.is_some();
        next
    }
}

// ---- the mute of the Quick Settings tile -------------------------------------------------------

/// Until when message notifications are muted as a whole; 0 is not.
static SNOOZE_UNTIL: AtomicI64 = AtomicI64::new(0);

pub fn set_snooze(until_ms: i64) {
    SNOOZE_UNTIL.store(until_ms, Ordering::SeqCst);
}

/// Whether the tile's mute is on: nothing is posted again only to add to it.
#[must_use]
pub fn muted(now_ms: i64) -> bool {
    SNOOZE_UNTIL.load(Ordering::SeqCst) > now_ms
}

/// Whether the tile's mute holds `notice` back.
pub(crate) fn snoozed(notice: &MessageNotice, now_ms: i64) -> bool {
    holds(SNOOZE_UNTIL.load(Ordering::SeqCst), notice, now_ms)
}

/// What the user asked to be reminded of still comes.
fn holds(until_ms: i64, notice: &MessageNotice, now_ms: i64) -> bool {
    until_ms > now_ms && !notice.reminder && notice.kind != NoticeKind::Snooze
}

// ---- between the screens and the phone ---------------------------------------------------------

/// What the phone's home screen can do, published by the platform for the screens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct Options {
    /// The account has an app passcode: nothing of a chat can be pinned.
    pub locked: bool,
    pub message_text: bool,
    pub snooze_until: i64,
    pub pin_widgets: bool,
    pub pin_shortcuts: bool,
    pub add_tiles: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinKind {
    Chat,
    Widget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Mute,
    Status,
}

/// What a screen asks of the phone.
#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    PinList,
    Pin { conv: ConvId, kind: PinKind },
    AddTile(Tile),
    MessageText(bool),
    Unmute,
}

zalo_redact::redacted_debug!(
    enum Request {
        PinList,
        Pin,
        AddTile,
        MessageText,
        Unmute,
    }
);

struct Bridge {
    options: Option<Options>,
    requests: Vec<Request>,
}

/// A leaf lock (docs/locks.md): nothing else is taken under it.
static BRIDGE: Mutex<Bridge> = Mutex::new(Bridge {
    options: None,
    requests: Vec::new(),
});

fn bridge<R>(f: impl FnOnce(&mut Bridge) -> R) -> R {
    f(&mut BRIDGE.lock().unwrap_or_else(PoisonError::into_inner))
}

pub fn publish_options(options: Options) {
    bridge(|b| b.options = Some(options));
}

/// `None` where there is no home screen to add to (everywhere but Android).
pub fn options() -> Option<Options> {
    bridge(|b| b.options)
}

fn request(request: Request) {
    bridge(|b| b.requests.push(request));
}

pub fn take_requests() -> Vec<Request> {
    bridge(|b| std::mem::take(&mut b.requests))
}

#[cfg(test)]
mod tests;
