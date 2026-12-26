//! The platform-independent half of the Android app's notifications and background delivery:
//! what a conversation's notification holds, when the network is worth a reconnect, the
//! "background delivery" switch and the settings the rules need between runs. The Java and JNI
//! half is `apps/zalor-android`. It lives here so it is tested on the desktop.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zalor_model::{Command, ConvId, MsgId, MuteUpdate, State};

use crate::account_prefs::AccountPrefs;
use crate::app_prefs::{AppPrefs, NotifyPrefs, ThemeChoice};
use crate::i18n::Lang;
use crate::mute::MuteList;
use crate::notify_faces::{Avatar, Faces, Sender};
use crate::notify_rules::NO_CHAT;
use crate::notify_rules::{Toast, newly_read};
use crate::shell::{MessageNotice, NoticeKind, ShellStatus};

// ---- the background delivery switch -----------------------------------------------------------

static BACKGROUND_DELIVERY: AtomicBool = AtomicBool::new(true);

type Leave = Box<dyn Fn() -> bool + Send>;
static LEAVE: Mutex<Option<Leave>> = Mutex::new(None);

/// Whether the user wants messages to keep arriving while the app is in the background.
pub fn background_delivery() -> bool {
    BACKGROUND_DELIVERY.load(Ordering::Relaxed)
}

pub fn set_background_delivery(on: bool) {
    BACKGROUND_DELIVERY.store(on, Ordering::Relaxed);
}

static START_AT_BOOT: AtomicBool = AtomicBool::new(false);

/// Whether the user wants the connection opened again after the phone restarts. Off unless
/// turned on.
pub fn start_at_boot() -> bool {
    START_AT_BOOT.load(Ordering::Relaxed)
}

pub fn set_start_at_boot(on: bool) {
    START_AT_BOOT.store(on, Ordering::Relaxed);
}

/// What Back on the chat list does instead of quitting: `handler` returns `true` when it put the
/// app in the background (quitting ends the connection).
pub fn set_leave_handler(handler: Leave) {
    *LEAVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(handler);
}

/// Runs the handler of [`set_leave_handler`].
pub fn leave_to_background() -> bool {
    LEAVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|handler| handler())
}

// ---- what the phone is asked to do ------------------------------------------------------------

static SHOW_IN_CAR: AtomicBool = AtomicBool::new(true);

/// Whether a car (Android Auto) is offered the message notifications. Never with an app lock.
pub fn show_in_car() -> bool {
    SHOW_IN_CAR.load(Ordering::Relaxed)
}

pub fn set_show_in_car(on: bool) {
    SHOW_IN_CAR.store(on, Ordering::Relaxed);
}

/// A conversation whose "Sound and priority" the user asks for.
pub struct ConversationSettings<'a> {
    pub conv: &'a ConvId,
    pub name: &'a str,
    pub avatar: &'a Avatar,
    pub group: bool,
}

type OpenSettings = Box<dyn Fn(&ConversationSettings<'_>) + Send>;
static OPEN_SETTINGS: Mutex<Option<OpenSettings>> = Mutex::new(None);

/// What opens the system's notification settings of a conversation. The handler runs with the
/// model locked and must not lock it.
pub fn set_conversation_settings_handler(handler: OpenSettings) {
    *OPEN_SETTINGS.lock().unwrap_or_else(PoisonError::into_inner) = Some(handler);
}

/// Whether the platform has such settings (only Android sets a handler).
#[must_use]
pub fn has_conversation_settings() -> bool {
    OPEN_SETTINGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

pub fn open_conversation_settings(conversation: &ConversationSettings<'_>) {
    let handler = OPEN_SETTINGS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(handler) = handler.as_ref() {
        handler(conversation);
    }
}

// ---- settings kept between runs ---------------------------------------------------------------

/// The part of the preferences that decides notifications (and the theme and language, which
/// would otherwise override the saved ones on start). The Android app keeps it in a private file.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a stored setting of its own"
)]
pub struct StoredPrefs {
    pub background_off: bool,
    pub start_at_boot: bool,
    /// "Show messages in the car" is off.
    pub car_off: bool,
    pub theme: ThemeChoice,
    pub language: String,
    pub notify: NotifyPrefs,
    /// Every account's mutes and the like, kept in files of their own
    /// ([`crate::account_prefs`]).
    #[serde(skip)]
    pub accounts: BTreeMap<String, AccountPrefs>,
    #[serde(skip)]
    pub unowned: Option<AccountPrefs>,
    pub app_lock: zalor_model::app_lock::LockStore,
    pub lock_after_idle: u16,
    /// Auto-download and how much message history is kept.
    pub files: zalor_model::storage::FilePrefs,
    pub look: crate::look::LookPrefs,
    /// Keys, contrast and motion.
    pub access: crate::app_prefs::AccessPrefs,
    /// The warning before a second account was accepted.
    pub accounts_warned: bool,
    /// What is picked inside a chat: the react button's emoji, the picker's recent and favourite
    /// ones, and sticker suggestions turned off.
    pub quick_reaction: String,
    pub emoji: crate::emoji_picker::KeptEmoji,
    pub sticker_suggest_off: bool,
    /// What else the file holds is written back: what has not moved yet is not lost.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl StoredPrefs {
    pub fn from_prefs(prefs: &AppPrefs, background: bool) -> Self {
        Self {
            background_off: !background,
            start_at_boot: start_at_boot(),
            car_off: false,
            theme: prefs.theme,
            language: prefs
                .language
                .map(|l| l.code().to_owned())
                .unwrap_or_default(),
            notify: prefs.notify,
            accounts: prefs.all_accounts(),
            unowned: prefs.unowned.as_deref().cloned(),
            app_lock: (*prefs.app_lock).clone(),
            lock_after_idle: prefs.lock_after_idle,
            files: prefs.files.clone(),
            look: prefs.look.clone(),
            access: prefs.access.clone(),
            accounts_warned: prefs.accounts_warned,
            quick_reaction: prefs.quick_reaction.clone(),
            emoji: (*prefs.emoji).clone(),
            sticker_suggest_off: !prefs.sticker_suggest,
            extra: serde_json::Map::new(),
        }
    }

    pub fn to_prefs(&self) -> AppPrefs {
        AppPrefs {
            theme: self.theme,
            language: Lang::from_code(&self.language),
            notify: self.notify,
            accounts: Arc::new(self.accounts.clone()),
            unowned: self.unowned.clone().map(Arc::new),
            app_lock: Arc::new(self.app_lock.clone()),
            lock_after_idle: self.lock_after_idle,
            files: self.files.clone(),
            look: self.look.clone(),
            access: self.access.clone(),
            accounts_warned: self.accounts_warned,
            quick_reaction: self.quick_reaction.clone(),
            emoji: Arc::new(self.emoji.clone()),
            sticker_suggest: !self.sticker_suggest_off,
            ..AppPrefs::default()
        }
    }
}

/// `mutes` with the server's changes the window has not applied yet: it draws nothing in the
/// background, and a chat muted on another device must stay quiet there too.
pub fn mutes_with_pending(mutes: &MuteList, pending: &[MuteUpdate], synced: bool) -> MuteList {
    let mut mutes = mutes.clone();
    for update in pending {
        match update {
            MuteUpdate::Replace(entries) => {
                if synced {
                    mutes = MuteList::default();
                }
                for e in entries {
                    mutes.mute(e.conv.as_str(), e.until_ms);
                }
            }
            MuteUpdate::One {
                conv,
                until_ms: Some(until),
            } => mutes.mute(conv.as_str(), *until),
            MuteUpdate::One { conv, .. } => mutes.unmute(conv.as_str()),
        }
    }
    mutes
}

// ---- conversation notifications ---------------------------------------------------------------

/// Lines kept per conversation (Android shows the last few).
const MAX_LINES: usize = 8;
/// A conversation that just made a sound stays quiet this long.
const ALERT_GAP: Duration = Duration::from_secs(5);

/// One message of a conversation's notification.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub sender: String,
    pub text: String,
    pub ts_ms: i64,
    /// The message the line tells, if it tells one.
    pub msg: Option<MsgId>,
    /// When that message disappears, in milliseconds.
    pub expires_ms: Option<i64>,
    /// A message somebody wrote, which can be liked.
    pub likeable: bool,
    /// The thumbnail of the line's photo, where the notification may show it.
    pub picture: Option<String>,
    /// Who wrote it, where their picture may show.
    pub sender_face: Option<Sender>,
}

/// Which notification channel a post belongs to, so that each kind can be set up by itself in
/// the system's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Direct,
    Group,
    /// A message that mentions the account or everyone.
    Mention,
    /// Birthdays, friend requests and the daily summary.
    Other,
    /// Reactions to the account's messages.
    Reaction,
    /// Due reminders and snoozes.
    Reminder,
}

/// A conversation's notification as it should look now.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one post"
)]
pub struct Post {
    pub conv: ConvId,
    pub title: String,
    pub group: bool,
    /// Oldest first.
    pub lines: Vec<Line>,
    /// Offer "Reply" and "Mark as read".
    pub actions: bool,
    /// Make a sound (or vibrate); otherwise update quietly.
    pub alert: bool,
    pub channel: Channel,
    /// The conversation's picture; none where the chat is not named.
    pub avatar_url: Option<String>,
    /// The conversation's picture as the app draws it, where the chat is named
    /// ([`Board::set_faces`]); it takes the place of `avatar_url`.
    pub face: Option<Avatar>,
    /// The chat is named and its text shown: it may get a shortcut and a bubble.
    pub named: bool,
    /// The message "Like" reacts to: the newest line's, where there is one and actions are on.
    pub like: Option<MsgId>,
}

impl Post {
    /// When every line has disappeared, so the system may take the whole notification down
    /// even if the app is not running by then; `None` while one of them stays.
    #[must_use]
    pub fn gone_at(&self) -> Option<i64> {
        self.lines
            .iter()
            .try_fold(0, |latest, line| Some(latest.max(line.expires_ms?)))
    }
}

/// What to do with a notification a message was taken out of.
#[derive(Clone, PartialEq, Eq)]
pub enum Withdrawn {
    /// Nothing is left of it.
    Cancel(ConvId),
    /// Show it again, without it and without a sound.
    Update(Box<Post>),
}

zalo_redact::redacted_debug!(struct Line { ts_ms });
zalo_redact::redacted_debug!(struct Post { conv, group, actions, alert });

#[derive(Default)]
struct Thread {
    lines: VecDeque<Line>,
    alerted: Option<Instant>,
    /// Whether the last message's text could show.
    preview: bool,
    /// The last post, without its lines.
    post: Option<Post>,
}

impl Thread {
    /// `post` with the lines as they are now.
    fn shown(&self, post: Post) -> Post {
        let like = self
            .lines
            .back()
            .filter(|line| post.actions && line.likeable)
            .and_then(|line| line.msg.clone());
        Post {
            lines: self.lines.iter().cloned().collect(),
            like,
            ..post
        }
    }
}

/// The conversation notifications on screen.
#[derive(Default)]
pub struct Board {
    threads: BTreeMap<ConvId, Thread>,
    /// The conversations with unread messages at the last report, sorted.
    unread: Vec<ConvId>,
    /// The messages that needed the user at the last report.
    unsent: usize,
}

/// What a report of the queue does to the notification about unsent messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsent {
    /// Say that this many were not sent.
    Say(usize),
    /// None is left.
    TakeDown,
}

impl Board {
    /// Takes how many queued messages need the user. It is said when the number grows while
    /// the app is not on screen (on screen the app says it itself).
    pub fn unsent(&mut self, count: usize, visible: bool) -> Option<Unsent> {
        let before = std::mem::replace(&mut self.unsent, count);
        match count {
            0 if before > 0 => Some(Unsent::TakeDown),
            _ if count > before && !visible => Some(Unsent::Say(count)),
            _ => None,
        }
    }

    /// Adds `notice`. `preview`: its text may be shown; `locked`: the app lock is on.
    pub fn push(
        &mut self,
        notice: MessageNotice,
        preview: bool,
        locked: bool,
        now: Instant,
    ) -> Post {
        let conv = notice.conv.clone();
        let (group, ts_ms) = (notice.group, notice.ts.millis());
        let hidden = locked || notice.private;
        let request = notice.request;
        // The daily summary is of no chat: nothing to answer, mark or keep a shortcut to.
        let no_chat = notice.kind == NoticeKind::CatchUp || conv.as_str() == NO_CHAT;
        let channel = if notice.reminder || notice.kind == NoticeKind::Snooze {
            Channel::Reminder
        } else if notice.kind == NoticeKind::Reaction {
            Channel::Reaction
        } else if request || notice.kind != NoticeKind::Message {
            Channel::Other
        } else if notice.mention {
            Channel::Mention
        } else if group {
            Channel::Group
        } else {
            Channel::Direct
        };
        let avatar_url = notice.avatar_url.clone().filter(|_| !hidden && preview);
        let likeable =
            !hidden && matches!(channel, Channel::Direct | Channel::Group | Channel::Mention);
        let (msg, expires_ms) = (notice.msg.clone(), notice.expires_ms);
        // Nothing to look at where the words are not shown either.
        let picture = notice.picture.clone().filter(|_| !hidden && preview);
        let conv_name = notice.conv_name.clone();
        let sender_name = notice.sender_name.clone();
        let (heading, mut text) = Toast::Conversation {
            latest: Box::new(notice),
            count: 1,
        }
        .content(preview);
        // `content` reads the global lock; the parameter covers a caller that knows better.
        if locked {
            crate::i18n::t("notify.locked").clone_into(&mut text);
        }
        let (title, sender) = if hidden {
            ("Zalo".to_owned(), "Zalo".to_owned())
        } else if request {
            (heading.clone(), heading)
        } else {
            (conv_name, sender_name)
        };
        let thread = self.threads.entry(conv.clone()).or_default();
        // Nothing written before the lock, or before previews were turned off, stays readable.
        if hidden || (thread.preview && !preview) {
            thread.lines.clear();
        }
        thread.preview = preview;
        thread.lines.push_back(Line {
            sender,
            text,
            ts_ms,
            msg,
            expires_ms,
            likeable,
            picture,
            sender_face: None,
        });
        while thread.lines.len() > MAX_LINES {
            thread.lines.pop_front();
        }
        let alert = thread
            .alerted
            .is_none_or(|at| now.duration_since(at) >= ALERT_GAP);
        if alert {
            thread.alerted = Some(now);
        }
        let post = Post {
            conv,
            title,
            group: group && !hidden,
            lines: Vec::new(),
            actions: !hidden && !request && !no_chat,
            alert,
            channel,
            avatar_url,
            face: None,
            named: !hidden && !request && !no_chat && preview,
            like: None,
        };
        thread.post = Some(post.clone());
        thread.shown(post)
    }

    /// Gives the newest line of `post`, and the conversation, their pictures. Only a
    /// notification that names the chat has any: otherwise, and without `faces` (an app lock),
    /// every one it held is forgotten.
    pub fn set_faces(&mut self, post: &mut Post, faces: Option<Faces>) {
        let Some(thread) = self.threads.get_mut(&post.conv) else {
            return;
        };
        if let Some(faces) = faces.filter(|_| post.named) {
            post.face = Some(faces.chat);
            if let Some(line) = thread.lines.back_mut() {
                line.sender_face = faces.sender;
            }
        } else {
            post.face = None;
            for line in &mut thread.lines {
                line.sender_face = None;
            }
        }
        post.lines = thread.lines.iter().cloned().collect();
        if let Some(kept) = &mut thread.post {
            kept.face.clone_from(&post.face);
        }
    }

    /// The notifications that show the picture at `url`, to be shown again now that it is
    /// here: without a sound.
    #[must_use]
    pub fn with_picture(&self, url: &str) -> Vec<Post> {
        self.threads
            .values()
            .filter(|t| {
                let chat = t.post.as_ref().and_then(|p| p.face.as_ref());
                chat.is_some_and(|face| face.uses(url))
                    || t.lines.iter().any(|l| {
                        l.picture.as_deref() == Some(url)
                            || l.sender_face.as_ref().is_some_and(|s| s.avatar.uses(url))
                    })
            })
            .filter_map(|t| {
                let post = t.post.clone()?;
                Some(t.shown(Post {
                    alert: false,
                    ..post
                }))
            })
            .collect()
    }

    /// Takes the message `msg` of `conv` out: it was recalled, deleted or disappeared. `None`
    /// when no notification holds it.
    pub fn withdraw(&mut self, conv: &ConvId, msg: &MsgId) -> Option<Withdrawn> {
        let thread = self.threads.get_mut(conv)?;
        let before = thread.lines.len();
        thread.lines.retain(|line| line.msg.as_ref() != Some(msg));
        if thread.lines.len() == before {
            return None;
        }
        let post = thread.post.clone().filter(|_| !thread.lines.is_empty());
        let Some(post) = post else {
            self.threads.remove(conv);
            return Some(Withdrawn::Cancel(conv.clone()));
        };
        Some(Withdrawn::Update(Box::new(thread.shown(Post {
            alert: false,
            ..post
        }))))
    }

    /// Takes the report of which conversations have unread messages (sorted) and returns those
    /// whose notifications should go: they were read, here or on another device.
    pub fn unread(&mut self, now: &[ConvId]) -> Vec<ConvId> {
        let read = newly_read(&self.unread, now);
        self.unread = now.to_vec();
        read.into_iter().filter(|conv| self.remove(conv)).collect()
    }

    /// Forgets every notification (the app lock engaged).
    pub fn clear(&mut self) {
        self.threads.clear();
    }

    /// Forgets `conv` (dismissed, read or replied to). Returns whether it was there.
    pub fn remove(&mut self, conv: &ConvId) -> bool {
        self.threads.remove(conv).is_some()
    }
}

/// Whether a reply or "mark as read" from `conv`'s notification may be carried out: not for a
/// chat that is gone or hidden meanwhile, another account's, or behind the lock.
#[must_use]
pub fn actionable(state: &State, conv: &ConvId, locked: bool) -> bool {
    state.account().is_some()
        && !state.switching_accounts()
        && state.conversation(conv).is_some()
        && !state.is_hidden(conv)
        && !locked
}

/// How long "Mute 1 hour" mutes.
pub const MUTE_HOUR_MS: i64 = 60 * 60 * 1000;

/// Mutes `conv` for an hour from `now_ms`, never shortening a longer mute. Returns the end.
pub fn mute_an_hour(mutes: &mut MuteList, conv: &ConvId, now_ms: i64) -> i64 {
    let until = (now_ms + MUTE_HOUR_MS).max(mutes.until(conv.as_str(), now_ms).unwrap_or(0));
    mutes.mute(conv.as_str(), until);
    until
}

/// The reaction "Like" sends.
const LIKE: &str = "/-strong";

/// Likes the message `msg` of `conv`; `None` when it is no longer there to like.
pub fn like(state: &mut State, conv: &ConvId, msg: &MsgId) -> Option<Command> {
    let uid = state.messages(conv)?.by_server_id(msg)?.uid;
    state.react(conv, uid, Some(LIKE))
}

// ---- the pictures notifications wait for --------------------------------------------------------

/// How many thumbnails are fetched for notifications at a time: a photo, the faces of the
/// senders of the lines and of a group's composite.
const MAX_PICTURES: usize = 12;
/// A picture that has not arrived by then is not waited for any more.
const PICTURE_WAIT: Duration = Duration::from_secs(60);

/// The thumbnails being fetched for notifications already shown.
#[derive(Default)]
pub struct Pictures(Vec<(String, Instant)>);

impl Pictures {
    /// Whether to fetch `url`: not one already waited for, and not too many at once.
    pub fn want(&mut self, url: &str, now: Instant) -> bool {
        self.0
            .retain(|(_, since)| now.duration_since(*since) < PICTURE_WAIT);
        let wanted = self.0.len() < MAX_PICTURES && !self.0.iter().any(|(u, _)| u == url);
        if wanted {
            self.0.push((url.to_owned(), now));
        }
        wanted
    }

    /// Stops waiting for what did not come in time.
    pub fn expire(&mut self, now: Instant) {
        self.0
            .retain(|(_, since)| now.duration_since(*since) < PICTURE_WAIT);
    }

    #[must_use]
    pub fn waiting(&self) -> Vec<String> {
        self.0.iter().map(|(url, _)| url.clone()).collect()
    }

    /// `url` arrived, or will not.
    pub fn done(&mut self, url: &str) {
        self.0.retain(|(u, _)| u != url);
    }
}

// ---- files on the way -------------------------------------------------------------------------

/// A transfer from this size on is worth a Live Update (Android 16).
const LONG_TRANSFER: u64 = 20_000_000;

/// The files being sent or fetched, for one progress notification that names none of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transfers {
    /// Uploads, when there are any; otherwise downloads.
    pub sending: bool,
    pub count: usize,
    /// 0 to 100 over all of them; `None` while a size is not known.
    pub percent: Option<u8>,
    pub long: bool,
}

/// What is on the way now; `None` when nothing is.
#[must_use]
pub fn transfers(state: &State) -> Option<Transfers> {
    let up: Vec<_> = state
        .all_uploads()
        .map(|u| Some((u.sent, u.total)))
        .collect();
    if up.is_empty() {
        let down: Vec<_> = state
            .file_downloads()
            .map(|(_, t)| t.and_then(|t| Some((t.done, t.total?))))
            .collect();
        total_of(false, &down)
    } else {
        total_of(true, &up)
    }
}

fn total_of(sending: bool, files: &[Option<(u64, u64)>]) -> Option<Transfers> {
    if files.is_empty() {
        return None;
    }
    let sums = files.iter().try_fold((0u64, 0u64), |(done, total), file| {
        let (d, t) = (*file)?;
        Some((done.saturating_add(d.min(t)), total.saturating_add(t)))
    });
    let percent = sums
        .filter(|(_, total)| *total > 0)
        .and_then(|(done, total)| u8::try_from(u128::from(done) * 100 / u128::from(total)).ok());
    Some(Transfers {
        sending,
        count: files.len(),
        percent,
        long: sums.is_some_and(|(_, total)| total >= LONG_TRANSFER),
    })
}

/// Cancels every upload, or every file download, as [`transfers`] counted them.
pub fn cancel_transfers(state: &mut State) -> Vec<Command> {
    let uploads: Vec<_> = state.all_uploads().map(|u| u.local_id).collect();
    if !uploads.is_empty() {
        return uploads
            .into_iter()
            .filter_map(|id| state.cancel_upload(id))
            .collect();
    }
    let urls: Vec<String> = state.file_downloads().map(|(u, _)| u.to_owned()).collect();
    urls.iter()
        .filter_map(|url| state.cancel_download(url))
        .collect()
}

/// The sign-in and the app lock as last reported.
#[derive(Default)]
pub struct Watch {
    pub signed_in: bool,
    pub locked: bool,
}

/// What a report of the two does to the notifications on screen.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Every one goes: the lock engaged, or the account signed out.
    pub cancel_all: bool,
    /// These were read, here or on another device.
    pub cancel: Vec<ConvId>,
    /// Signed in or out since the last report.
    pub signed_in_changed: bool,
    /// The lock engaged.
    pub locked_now: bool,
}

impl Board {
    /// Takes a report of the window: signed in, locked, and the unread conversations.
    pub fn status(&mut self, watch: &mut Watch, status: &ShellStatus) -> Seen {
        let locked_now = status.locked && !watch.locked;
        let signed_in_changed = status.signed_in != watch.signed_in;
        (watch.signed_in, watch.locked) = (status.signed_in, status.locked);
        // What is held was written before the lock.
        if locked_now {
            self.clear();
        }
        let signed_out = signed_in_changed && !status.signed_in;
        let cancel = if status.signed_in {
            self.unread(&status.unread_convs)
        } else {
            if signed_out {
                *self = Self::default();
            }
            Vec::new()
        };
        Seen {
            cancel_all: locked_now || signed_out,
            cancel,
            signed_in_changed,
            locked_now,
        }
    }
}

// ---- reconnecting -----------------------------------------------------------------------------

/// The least time between two reconnects asked for by the platform.
const RECONNECT_GAP: Duration = Duration::from_secs(10);

/// Decides which network reports are worth a reconnect: a different default network than before
/// (Wi-Fi to mobile data, or back after none), or leaving Doze.
#[derive(Default)]
pub struct NetworkGate {
    /// The default network; `None` after it was lost.
    current: Option<i64>,
    /// A network has been reported: the next different one is a change.
    started: bool,
    /// The last reconnect asked for: when, and for which reason.
    asked: Option<(Instant, Option<i64>)>,
}

impl NetworkGate {
    /// The default network is now `id`. The first report is the network the app started on.
    pub fn available(&mut self, id: i64, now: Instant) -> bool {
        let changed = self.started && self.current != Some(id);
        let returned = self.offline();
        (self.current, self.started) = (Some(id), true);
        if returned {
            // Whatever was asked for before found no network.
            self.asked = Some((now, Some(id)));
            return true;
        }
        changed && self.ask(Some(id), now)
    }

    pub fn lost(&mut self, id: i64) {
        if self.current == Some(id) {
            self.current = None;
        }
    }

    /// Whether the last network that was reported is gone.
    pub fn offline(&self) -> bool {
        self.started && self.current.is_none()
    }

    /// The device left Doze.
    pub fn woke(&mut self, now: Instant) -> bool {
        self.ask(None, now)
    }

    /// `reason` is the new network, or `None` for waking. Only a repeat of the same reason is
    /// held back.
    fn ask(&mut self, reason: Option<i64>, now: Instant) -> bool {
        let due = self
            .asked
            .is_none_or(|(at, last)| last != reason || now.duration_since(at) >= RECONNECT_GAP);
        if due {
            self.asked = Some((now, reason));
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use zalor_model::{MuteEntry, Timestamp};

    use super::*;

    fn notice(conv: &str, text: &str) -> MessageNotice {
        MessageNotice {
            conv: ConvId::new(conv),
            conv_name: "Nhóm".into(),
            group: true,
            sender_name: "Lan".into(),
            sender: None,
            preview: text.into(),
            ts: Timestamp(1),
            request: false,
            mention: false,
            everyone: false,
            reminder: false,
            msg: None,
            expires_ms: None,
            avatar_url: None,
            private: false,
            picture: None,
            kind: NoticeKind::Message,
        }
    }

    #[test]
    fn like_is_offered_only_for_a_message_that_can_be_answered() {
        let with_msg = |kind, private| {
            let mut n = notice("a", "x");
            n.msg = Some(MsgId::new("m1"));
            n.kind = kind;
            n.private = private;
            Board::default().push(n, true, false, Instant::now())
        };
        let post = with_msg(NoticeKind::Message, false);
        assert_eq!(post.like, Some(MsgId::new("m1")));
        let reaction = with_msg(NoticeKind::Reaction, false);
        assert!(reaction.like.is_none() && reaction.channel == Channel::Reaction);
        assert!(with_msg(NoticeKind::Message, true).like.is_none());
        assert_eq!(
            with_msg(NoticeKind::Snooze, false).channel,
            Channel::Reminder
        );
    }

    #[test]
    fn an_hour_of_mute_does_not_cut_a_longer_one_short() {
        let (mut mutes, conv) = (MuteList::default(), ConvId::new("a"));
        assert_eq!(mute_an_hour(&mut mutes, &conv, 10), 10 + MUTE_HOUR_MS);
        mutes.mute("a", i64::MAX);
        assert_eq!(mute_an_hour(&mut mutes, &conv, 10), i64::MAX);
    }

    #[test]
    fn transfers_are_counted_together_and_named_nowhere() {
        assert_eq!(total_of(true, &[]), None);
        let t = total_of(true, &[Some((5, 10)), Some((0, 10))]).unwrap();
        assert_eq!((t.count, t.percent, t.long), (2, Some(25), false));
        let unknown = total_of(false, &[Some((5, 10)), None]).unwrap();
        assert_eq!((unknown.percent, unknown.long), (None, false));
        assert!(total_of(true, &[Some((0, LONG_TRANSFER))]).unwrap().long);
    }

    #[test]
    fn a_picture_is_kept_only_where_the_words_are_shown() {
        let show = |preview, private, locked| {
            let mut n = notice("a", "x");
            n.picture = Some("u".into());
            n.private = private;
            let mut board = Board::default();
            let post = board.push(n, preview, locked, Instant::now());
            let again = board.with_picture("u");
            assert!(again.iter().all(|p| !p.alert));
            (post.lines[0].picture.is_some(), again.len())
        };
        assert_eq!(show(true, false, false), (true, 1));
        assert_eq!(show(false, false, false), (false, 0));
        assert_eq!(show(true, true, false), (false, 0));
        assert_eq!(show(true, false, true), (false, 0));
    }

    #[test]
    fn only_a_few_pictures_are_fetched_at_once() {
        let (mut pictures, now) = (Pictures::default(), Instant::now());
        for i in 0..MAX_PICTURES {
            assert!(pictures.want(&i.to_string(), now));
        }
        assert!(!pictures.want("0", now) && !pictures.want("more", now));
        pictures.done("0");
        assert!(pictures.want("more", now));
        assert!(pictures.want("late", now + PICTURE_WAIT));
        assert_eq!(pictures.waiting(), ["late"]);
    }

    #[test]
    fn the_daily_summary_offers_no_reply_and_no_shortcut() {
        let mut summary = notice("catchup:", "2 chats");
        summary.kind = NoticeKind::CatchUp;
        let post = Board::default().push(summary, true, false, Instant::now());
        assert!(!post.actions && !post.named);
    }

    #[test]
    fn the_lock_and_a_sign_out_take_every_notification_away() {
        let mut board = Board::default();
        let mut watch = Watch::default();
        let report = |signed_in, locked, unread: &[&str]| ShellStatus {
            signed_in,
            locked,
            unread_convs: unread.iter().map(|c| ConvId::new(*c)).collect(),
            ..ShellStatus::default()
        };
        let seen = board.status(&mut watch, &report(true, false, &["a", "b"]));
        assert!(seen.signed_in_changed && !seen.cancel_all);
        let push = |board: &mut Board, conv| {
            board.push(notice(conv, "x"), true, false, Instant::now());
        };
        push(&mut board, "a");
        push(&mut board, "b");
        let seen = board.status(&mut watch, &report(true, false, &["b"]));
        assert_eq!(seen.cancel, [ConvId::new("a")]);
        let seen = board.status(&mut watch, &report(true, true, &["b"]));
        assert!(seen.cancel_all && seen.locked_now);
        assert!(!board.remove(&ConvId::new("b")));
        // Staying locked takes nothing more away.
        push(&mut board, "b");
        assert!(
            !board
                .status(&mut watch, &report(true, true, &["b"]))
                .cancel_all
        );
        let seen = board.status(&mut watch, &report(false, false, &[]));
        assert!(seen.cancel_all && seen.signed_in_changed && seen.cancel.is_empty());
        assert!(!board.remove(&ConvId::new("b")));
    }

    #[test]
    fn a_notification_acts_only_on_a_chat_that_may_be_touched() {
        let mut state = State::new();
        let conv = ConvId::new("a");
        assert!(!actionable(&state, &conv, false), "signed out");
        state.apply(zalor_model::ClientEvent::LoggedIn(zalor_model::Account {
            user_id: zalor_model::UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(!actionable(&state, &conv, false), "no such chat");
        state.apply(zalor_model::ClientEvent::ConversationsLoaded(vec![
            zalor_model::Conversation::new(
                conv.clone(),
                zalor_model::ConversationKind::Direct {
                    peer: zalor_model::UserId::new("a"),
                },
                "A",
            ),
        ]));
        assert!(actionable(&state, &conv, false));
        assert!(!actionable(&state, &conv, true), "behind the lock");
    }

    #[test]
    fn a_withdrawn_message_leaves_its_notification() {
        let mut board = Board::default();
        let now = Instant::now();
        let push = |board: &mut Board, id: &str, text: &str| {
            let mut n = notice("g", text);
            n.msg = Some(MsgId::new(id));
            board.push(n, true, false, now)
        };
        push(&mut board, "1", "one");
        push(&mut board, "2", "two");
        let conv = ConvId::new("g");
        assert!(board.withdraw(&conv, &MsgId::new("9")).is_none());
        let Some(Withdrawn::Update(post)) = board.withdraw(&conv, &MsgId::new("2")) else {
            panic!("an update");
        };
        let texts: Vec<_> = post.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!((texts, post.alert), (vec!["one"], false));
        // What comes later does not bring it back.
        assert_eq!(push(&mut board, "3", "three").lines.len(), 2);
        board.withdraw(&conv, &MsgId::new("1"));
        assert!(matches!(
            board.withdraw(&conv, &MsgId::new("3")),
            Some(Withdrawn::Cancel(c)) if c == conv
        ));
        assert!(!board.remove(&conv));
    }

    #[test]
    fn a_notification_goes_by_itself_only_when_all_of_it_disappears() {
        let mut board = Board::default();
        let now = Instant::now();
        let mut push = |expires_ms| {
            let mut n = notice("g", "x");
            n.expires_ms = expires_ms;
            board.push(n, true, false, now).gone_at()
        };
        assert_eq!(push(Some(5)), Some(5));
        assert_eq!(push(Some(3)), Some(5));
        assert_eq!(push(None), None);
    }

    #[test]
    fn a_conversation_groups_its_messages_and_sounds_once_in_a_burst() {
        let mut board = Board::default();
        let start = Instant::now();
        let first = board.push(notice("g", "one"), true, false, start);
        assert!(first.alert && first.actions && first.group);
        assert_eq!(first.title, "Nhóm");
        let second = board.push(
            notice("g", "two"),
            true,
            false,
            start + Duration::from_secs(1),
        );
        assert!(!second.alert);
        let texts: Vec<_> = second.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["one", "two"]);
        assert!(
            board
                .push(notice("g", "three"), true, false, start + ALERT_GAP)
                .alert
        );
        for i in 0..20 {
            board.push(notice("g", &i.to_string()), true, false, start);
        }
        assert_eq!(
            board.push(notice("g", "x"), true, false, start).lines.len(),
            MAX_LINES
        );
    }

    #[test]
    fn previews_off_keep_the_text_out() {
        let mut board = Board::default();
        let post = board.push(notice("g", "secret"), false, false, Instant::now());
        assert!(!post.lines[0].text.contains("secret"));
        // Turned off later: the text already held does not come back with the next message.
        board.push(notice("h", "secret"), true, false, Instant::now());
        let post = board.push(notice("h", "secret"), false, false, Instant::now());
        assert!(post.lines.iter().all(|l| !l.text.contains("secret")));
    }

    #[test]
    fn clearing_forgets_the_text() {
        let mut board = Board::default();
        let now = Instant::now();
        board.push(notice("g", "one"), true, false, now);
        board.clear();
        assert_eq!(
            board.push(notice("g", "two"), true, false, now).lines.len(),
            1
        );
    }

    #[test]
    fn locked_or_hidden_tells_nothing_and_offers_no_actions() {
        for (locked, private) in [(true, false), (false, true)] {
            let mut board = Board::default();
            let now = Instant::now();
            board.push(notice("g", "secret"), true, false, now);
            let mut n = notice("g", "secret");
            n.private = private;
            let post = board.push(n, true, locked, now);
            assert_eq!(post.title, "Zalo");
            assert!(!post.actions && !post.group);
            assert_eq!(post.lines.len(), 1, "older text is dropped");
            assert!(
                post.lines
                    .iter()
                    .all(|l| l.sender == "Zalo" && !l.text.contains("secret"))
            );
        }
    }

    #[test]
    fn a_friend_request_has_no_actions() {
        let mut board = Board::default();
        let mut n = notice("u", "hi");
        n.request = true;
        assert!(!board.push(n, true, false, Instant::now()).actions);
    }

    #[test]
    fn reading_a_conversation_clears_only_its_notification() {
        let mut board = Board::default();
        let now = Instant::now();
        let (a, b) = (ConvId::new("a"), ConvId::new("b"));
        board.push(notice("a", "1"), true, false, now);
        board.push(notice("b", "2"), true, false, now);
        assert!(board.unread(&[a.clone(), b.clone()]).is_empty());
        assert_eq!(
            board.unread(std::slice::from_ref(&b)),
            std::slice::from_ref(&a)
        );
        assert!(!board.remove(&a) && board.remove(&b));
        // Never on screen: nothing to take away.
        assert!(board.unread(&[]).is_empty());
    }

    #[test]
    fn pending_server_mutes_apply_before_the_window_does() {
        let mut mutes = MuteList::default();
        mutes.mute("a", i64::MAX);
        let one = |conv: &str, until_ms| MuteUpdate::One {
            conv: ConvId::new(conv),
            until_ms,
        };
        let got = mutes_with_pending(&mutes, &[one("b", Some(i64::MAX)), one("a", None)], true);
        assert!(got.is_muted("b", 0) && !got.is_muted("a", 0));
        let replace = MuteUpdate::Replace(vec![MuteEntry {
            conv: ConvId::new("c"),
            until_ms: i64::MAX,
        }]);
        let first = mutes_with_pending(&mutes, std::slice::from_ref(&replace), false);
        assert!(first.is_muted("a", 0) && first.is_muted("c", 0));
        let synced = mutes_with_pending(&mutes, &[replace], true);
        assert!(!synced.is_muted("a", 0) && synced.is_muted("c", 0));
    }

    #[test]
    fn stored_prefs_round_trip() {
        let mut prefs = AppPrefs {
            account: Some("1".into()),
            ..AppPrefs::default()
        };
        prefs.notify.preview = false;
        prefs.language = Some(Lang::Vi);
        Arc::make_mut(&mut prefs.mutes).mute("a", i64::MAX);
        prefs.access.high_contrast = true;
        prefs.access.reduce_motion = true;
        let stored = StoredPrefs::from_prefs(&prefs, false);
        let json = serde_json::to_string(&stored).unwrap();
        // The account's part is kept in its own file, not here.
        assert!(!json.contains("mutes"), "{json}");
        let mut back: StoredPrefs = serde_json::from_str(&json).unwrap();
        back.accounts.clone_from(&stored.accounts);
        assert!(back == stored && back.background_off);
        let mut shown = back.to_prefs();
        assert!(shown.mutes.is_empty(), "nobody is signed in");
        shown.switch_account(Some("1"));
        assert_eq!(shown, prefs);
        // A missing file or field keeps delivery on.
        let empty: StoredPrefs = serde_json::from_str("{}").unwrap();
        assert!(!empty.background_off && empty.notify.enabled);
    }

    #[test]
    fn only_a_changed_network_or_a_wake_reconnects() {
        let mut gate = NetworkGate::default();
        let t = Instant::now();
        assert!(!gate.available(1, t), "the network the app started on");
        assert!(!gate.available(1, t));
        assert!(gate.available(2, t));
        assert!(
            gate.available(3, t + Duration::from_secs(1)),
            "another network"
        );
        gate.lost(3);
        assert!(gate.available(3, t + RECONNECT_GAP), "back after a loss");
        gate.lost(99);
        assert!(!gate.available(3, t + RECONNECT_GAP * 2));
        assert!(gate.woke(t + RECONNECT_GAP * 3));
        assert!(!gate.woke(t + RECONNECT_GAP * 3 + Duration::from_secs(1)));
        // Gone and back within the gap: the network returning is a reason of its own.
        gate.lost(3);
        assert!(gate.available(3, t + RECONNECT_GAP * 3 + Duration::from_secs(2)));
    }

    #[test]
    fn posts_say_their_channel_and_keep_hidden_chats_unnamed() {
        let mut board = Board::default();
        let push = |board: &mut Board, change: fn(&mut MessageNotice), preview, locked| {
            let mut n = notice("g", "hi");
            n.avatar_url = Some("https://example.test/a.jpg".into());
            change(&mut n);
            board.push(n, preview, locked, Instant::now())
        };
        let post = push(&mut board, |_| {}, true, false);
        assert_eq!(post.channel, Channel::Group);
        assert!(post.named && post.avatar_url.is_some());
        assert_eq!(
            push(&mut board, |n| n.group = false, true, false).channel,
            Channel::Direct
        );
        assert_eq!(
            push(&mut board, |n| n.mention = true, true, false).channel,
            Channel::Mention
        );
        assert_eq!(
            push(&mut board, |n| n.reminder = true, true, false).channel,
            Channel::Reminder
        );
        assert!(!push(&mut board, |_| {}, false, false).named);
        for post in [
            push(&mut board, |n| n.private = true, true, false),
            push(&mut board, |_| {}, true, true),
        ] {
            assert!(!post.named && post.avatar_url.is_none(), "{:?}", post.group);
        }
    }

    #[test]
    fn unsent_messages_are_told_of_while_the_app_is_away_and_once() {
        let mut board = Board::default();
        assert_eq!(board.unsent(0, false), None);
        assert_eq!(board.unsent(1, false), Some(Unsent::Say(1)));
        assert_eq!(board.unsent(1, false), None, "not again");
        assert_eq!(board.unsent(3, false), Some(Unsent::Say(3)));
        assert_eq!(board.unsent(2, false), None);
        assert_eq!(board.unsent(0, false), Some(Unsent::TakeDown));
        assert_eq!(board.unsent(1, true), None, "on screen");
    }
}
