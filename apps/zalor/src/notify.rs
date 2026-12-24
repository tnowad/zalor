//! Desktop notifications for new messages.
//!
//! The model thread hands [`MessageNotice`]s to a [`Notifier`] thread ([`NoticeSink`]), whether or
//! not the window exists. That thread decides whether to show them ([`should_notify`]), coalesces
//! bursts ([`Coalescer`]) and shows them through `notify-rust`. Showing never runs on the UI or
//! model thread, because a D-Bus round trip (or its timeout when no notification daemon runs)
//! must not stall either.
//!
//! Clicking a notification opens the window (creating it if it was closed to the tray) and its
//! conversation on Linux, where the XDG notification spec reports the default action over D-Bus. notify-rust does not report clicks on Windows or macOS;
//! there a click only brings the app forward the way the OS does it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use zalor_model::ConvId;
use zalor_ui::i18n::{t, tf};
use zalor_ui::{
    CallNotice, CallTone, MessageNotice, NoticeKind, NoticeSink, ShellSender, ShellStatus,
};

use crate::ringer::{Ringer, Tone};

use crate::dbus_extras::Caps;
use crate::settings::{Settings, SharedSettings};

/// Whether a notice should become a notification at all: notifications are on, the account is
/// not in busy mode (the official client skips both the notification and its sound then) and
/// nobody is looking at its conversation. A focused window with another conversation open still
/// notifies, as the official client does (it only skips the conversation that is open).
pub fn should_notify(settings: &Settings, status: &ShellStatus, conv: &ConvId) -> bool {
    settings.notifications && !status.busy && !status.attending(conv)
}

/// The time of day the per-message decisions need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// Milliseconds since the epoch.
    pub now_ms: i64,
    /// Minutes since local midnight.
    pub minute_of_day: u16,
}

impl Clock {
    pub fn now() -> Self {
        use chrono::Timelike;
        let now = chrono::Local::now();
        Self {
            now_ms: now.timestamp_millis(),
            // At most 23 * 60 + 59.
            minute_of_day: u16::try_from(now.hour() * 60 + now.minute()).unwrap_or(0),
        }
    }
}

/// Whether this particular message may notify: its conversation is not muted and it is not in
/// the do-not-disturb hours or a timed do-not-disturb. Combine with [`should_notify`].
///
/// A muted group still notifies for a message that mentions the account or everyone (the
/// official client checks `isGroupMentionMeMuted` / `isGroupMentionAllMuted` for muted groups),
/// unless that is switched off. A conversation with its own choice
/// ([`zalor_ui::MuteExceptions`]) follows that instead, reminders included.
pub fn notice_allowed(settings: &Settings, notice: &MessageNotice, clock: Clock) -> bool {
    let muted = settings.mutes.is_muted(notice.conv.as_str(), clock.now_ms);
    let through = zalor_ui::exceptions_of(
        &settings.mute_exceptions,
        notice.conv.as_str(),
        settings.notify_muted_mentions,
    );
    let breaks_mute = (notice.mention
        && if notice.everyone {
            through.all
        } else {
            through.me
        })
        || (notice.reminder && through.reminders);
    // The tray's timed do-not-disturb (one hour, until tomorrow, mute all).
    let timed_dnd = settings.dnd_until_ms > clock.now_ms;
    // The 1-1 and group switches; a friend request is neither.
    let kind_on = if notice.kind == NoticeKind::Birthday {
        settings.notify_birthdays
    } else if notice.request {
        true
    } else if notice.group {
        settings.notify_groups && (notice.kind != NoticeKind::Reaction || settings.notify_reactions)
    } else {
        settings.notify_direct && (notice.kind != NoticeKind::Reaction || settings.notify_reactions)
    };
    kind_on
        && (!muted || breaks_mute)
        && !settings.dnd.active_at(clock.minute_of_day)
        && !settings.paused_at(clock.now_ms)
        && !timed_dnd
}

/// The desktop's own Do Not Disturb is on and the user follows it. Messages only: calls ring.
pub fn silenced_by_system(settings: &Settings) -> bool {
    settings.follow_system_dnd && crate::system::dnd_active()
}

/// Whether a call notice may become a notification: notifications and call notifications are
/// on, and for a group call its group is not muted. A 1-1 call rings even in a muted chat, and
/// every call even in the do-not-disturb hours. "Stopped ringing" always passes (it only
/// replaces a ringing notification that was shown).
pub fn call_allowed(settings: &Settings, notice: &CallNotice, clock: Clock) -> bool {
    if !settings.notifications || !settings.notify_calls {
        return false;
    }
    match notice {
        CallNotice::Incoming {
            conv, group: true, ..
        } => !settings.mutes.is_muted(conv.as_str(), clock.now_ms),
        CallNotice::Incoming { conv, .. } => !settings.muted_callers.contains(conv.as_str()),
        CallNotice::Over { .. } => true,
    }
}

/// The sound to loop for a call. The ringtone follows the call notifications and the sound
/// switch (and a muted group stays silent); the ringback of our own call always plays.
pub fn tone_allowed(settings: &Settings, tone: &CallTone, clock: Clock) -> Option<Tone> {
    match tone {
        CallTone::Ringback => Some(Tone::Ringback),
        CallTone::Ringtone { conv, group } => {
            let muted = if *group {
                settings.mutes.is_muted(conv.as_str(), clock.now_ms)
            } else {
                settings.muted_callers.contains(conv.as_str())
            };
            (settings.notifications && settings.notify_calls && settings.notify_sound && !muted)
                .then_some(Tone::Ringtone)
        }
    }
}

/// Limits for [`Coalescer`].
#[derive(Clone, Copy, Debug)]
pub struct CoalesceLimits {
    /// After a conversation's notification, further messages in it wait this long and are then
    /// shown as one.
    pub per_conversation: Duration,
    /// At most `burst` notifications in any `window`. Beyond that, everything due is merged into
    /// one summary.
    pub burst: usize,
    pub window: Duration,
}

impl Default for CoalesceLimits {
    fn default() -> Self {
        Self {
            per_conversation: Duration::from_secs(5),
            burst: 3,
            window: Duration::from_secs(10),
        }
    }
}

/// One notification to show.
#[derive(Clone, PartialEq, Eq)]
pub enum Toast {
    /// `count` messages in one conversation; `latest` is the newest.
    Conversation { latest: MessageNotice, count: u32 },
    /// Messages in several conversations, merged because of the rate limit.
    Summary { messages: u32, conversations: u32 },
}

zalo_redact::redacted_debug!(
    enum Toast {
        Conversation,
        Summary,
    }
);

impl Toast {
    /// The conversation a click should open.
    pub fn conv(&self) -> Option<&ConvId> {
        match self {
            Self::Conversation { latest, .. } => Some(&latest.conv),
            Self::Summary { .. } => None,
        }
    }

    /// The picture to show: the group's or the sender's avatar (a URL).
    pub fn avatar_url(&self) -> Option<&str> {
        match self {
            Self::Conversation { latest, .. } => latest.avatar_url.as_deref(),
            Self::Summary { .. } => None,
        }
    }

    /// A friend request, which cannot be replied to or marked read.
    pub fn is_request(&self) -> bool {
        matches!(self, Self::Conversation { latest, .. } if latest.request)
    }

    /// About a hidden chat: no picture, mark-as-read or inline reply.
    pub fn is_private(&self) -> bool {
        matches!(self, Self::Conversation { latest, .. } if latest.private)
    }

    /// Who a reply goes to: the group, or the person.
    pub fn reply_target(&self) -> Option<&str> {
        match self {
            Self::Conversation { latest, .. } => Some(&latest.conv_name),
            Self::Summary { .. } => None,
        }
    }

    /// `(summary, body)` of the notification.
    pub fn content(&self, show_preview: bool) -> (String, String) {
        // Locked: the original replaces title and text (`STR_PASS_CODE_NOTIFY_MESSAGE`).
        if zalor_ui::app_lock_ui::is_locked() {
            return ("Zalo".to_owned(), t("notify.locked").to_owned());
        }
        // A hidden chat: no sender, group or text, whatever the preview setting.
        if matches!(self, Self::Conversation { latest, .. } if latest.private) {
            return ("Zalo".to_owned(), t("notify.locked").to_owned());
        }
        match self {
            Self::Conversation { latest, count } if latest.request => {
                // A friend request: who asked, and the greeting when previews are on.
                let body = if show_preview && !latest.preview.is_empty() {
                    format!("{}: {}", latest.sender_name, latest.preview)
                } else if *count > 1 {
                    tf("notify.n_new", &[("n", &count.to_string())])
                } else {
                    latest.sender_name.clone()
                };
                (t("notify.friend_request").to_owned(), body)
            }
            Self::Conversation { latest, count } => {
                // "Sender (Group)" in a group, the sender in a 1-1 chat.
                let title = if latest.group && latest.conv_name != latest.sender_name {
                    format!("{} ({})", latest.sender_name, latest.conv_name)
                } else {
                    latest.sender_name.clone()
                };
                // Reactions and birthdays carry no message text.
                let show_preview = show_preview || latest.kind != NoticeKind::Message;
                let text = if show_preview {
                    latest.preview.clone()
                } else if latest.mention {
                    t("notify.mentioned").to_owned()
                } else {
                    t("notify.new_message").to_owned()
                };
                let body = match (*count, show_preview) {
                    (1, _) => text,
                    (n, true) => {
                        format!("{}\n{text}", tf("notify.n_new", &[("n", &n.to_string())]))
                    }
                    (n, false) => tf("notify.n_new", &[("n", &n.to_string())]),
                };
                (title, body)
            }
            Self::Summary {
                messages,
                conversations,
            } => (
                "zalor".to_owned(),
                tf(
                    "notify.summary",
                    &[
                        ("messages", &messages.to_string()),
                        ("conversations", &conversations.to_string()),
                    ],
                ),
            ),
        }
    }
}

#[derive(Debug)]
struct Pending {
    latest: MessageNotice,
    count: u32,
}

/// Turns a stream of notices into a rate-limited stream of [`Toast`]s. Pure: time is passed in.
///
/// - The first message in a quiet conversation is shown at once.
/// - More messages in that conversation within `per_conversation` are held, then shown as one
///   "N new messages" notification (which replaces the previous one where the platform can).
/// - If more conversations are due than the burst budget allows, they become one summary.
#[derive(Debug)]
pub struct Coalescer {
    limits: CoalesceLimits,
    pending: BTreeMap<ConvId, Pending>,
    last_shown: HashMap<ConvId, Instant>,
    /// When recent toasts were shown, oldest first, within `limits.window`.
    shown: VecDeque<Instant>,
}

impl Coalescer {
    pub fn new(limits: CoalesceLimits) -> Self {
        Self {
            limits,
            pending: BTreeMap::new(),
            last_shown: HashMap::new(),
            shown: VecDeque::new(),
        }
    }

    /// Adds a notice and returns what is due now.
    pub fn push(&mut self, notice: MessageNotice, now: Instant) -> Vec<Toast> {
        match self.pending.get_mut(&notice.conv) {
            Some(p) => {
                p.count += 1;
                // A mention in the burst keeps showing as one.
                let mention = p.latest.mention || notice.mention;
                p.latest = notice;
                p.latest.mention = mention;
            }
            None => {
                self.pending.insert(
                    notice.conv.clone(),
                    Pending {
                        latest: notice,
                        count: 1,
                    },
                );
            }
        }
        self.poll(now)
    }

    /// These conversations were read: drop what is held back for them.
    pub fn forget(&mut self, convs: &[ConvId]) {
        for conv in convs {
            self.pending.remove(conv);
        }
    }

    /// The user is looking at the window: drop everything held back.
    pub fn clear(&mut self) {
        self.pending.clear();
    }

    fn due(&self, conv: &ConvId, now: Instant) -> bool {
        self.last_shown
            .get(conv)
            .is_none_or(|t| now.duration_since(*t) >= self.limits.per_conversation)
    }

    /// Returns the toasts that are due at `now`.
    pub fn poll(&mut self, now: Instant) -> Vec<Toast> {
        while self
            .shown
            .front()
            .is_some_and(|t| now.duration_since(*t) >= self.limits.window)
        {
            self.shown.pop_front();
        }
        self.last_shown
            .retain(|_, t| now.duration_since(*t) < self.limits.per_conversation);

        let due: Vec<ConvId> = self
            .pending
            .keys()
            .filter(|c| self.due(c, now))
            .cloned()
            .collect();
        let budget = self.limits.burst.saturating_sub(self.shown.len());
        if due.is_empty() || budget == 0 {
            return Vec::new();
        }
        let mut toasts = Vec::new();
        if due.len() <= budget {
            for conv in due {
                if let Some(p) = self.pending.remove(&conv) {
                    toasts.push(Toast::Conversation {
                        latest: p.latest,
                        count: p.count,
                    });
                }
                self.last_shown.insert(conv, now);
                self.shown.push_back(now);
            }
        } else {
            let (mut messages, mut conversations) = (0, 0);
            for conv in due {
                if let Some(p) = self.pending.remove(&conv) {
                    messages += p.count;
                    conversations += 1;
                }
                self.last_shown.insert(conv, now);
            }
            self.shown.push_back(now);
            toasts.push(Toast::Summary {
                messages,
                conversations,
            });
        }
        toasts
    }

    /// When [`Self::poll`] next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        // `None` inside: a conversation that is due now, waiting only for the burst budget.
        let conv_due = self
            .pending
            .keys()
            .map(|c| {
                self.last_shown
                    .get(c)
                    .map(|t| *t + self.limits.per_conversation)
            })
            .min()?;
        let budget_free = if self.shown.len() >= self.limits.burst {
            self.shown.front().map(|t| *t + self.limits.window)
        } else {
            None
        };
        match (conv_due, budget_free) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}
/// How one toast is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShowOptions {
    /// Put the message text in the notification.
    pub preview: bool,
    /// The notification sound is on: the server plays it when it can, else zalor does.
    pub sound: bool,
}

/// Shows toasts. The real one uses notify-rust; tests record.
pub trait Toaster: Send + 'static {
    fn show(&mut self, toast: &Toast, options: ShowOptions);

    /// Plays the notification sound, once for a batch of toasts, unless the server plays it.
    fn sound(&mut self) {}

    /// These conversations were read (here or on another device): take their notifications
    /// away.
    fn close_read(&mut self, _convs: &[ConvId]) {}

    /// A call rings (with accept and decline) or stopped ringing.
    fn call(&mut self, notice: &CallNotice);

    /// Starts looping `tone`, or silences it (`None`).
    fn ring(&mut self, _tone: Option<Tone>) {}
}

/// `(summary, body)` of a call notification.
pub fn call_content(notice: &CallNotice) -> (String, String) {
    match notice {
        CallNotice::Incoming {
            peer_name,
            video,
            group,
            ..
        } => {
            let what = match (*group, *video) {
                (true, true) => t("notify.incoming_group_video"),
                (true, false) => t("notify.incoming_group_call"),
                (false, true) => t("notify.incoming_video"),
                (false, false) => t("notify.incoming_call"),
            };
            (peer_name.clone(), format!("{what} · zalor"))
        }
        CallNotice::Over { text, .. } => ("zalor".to_owned(), text.clone()),
    }
}

/// Messages to the notifier thread.
enum Msg {
    Notice(MessageNotice, ShellStatus),
    Call(CallNotice),
    Tone(Option<CallTone>),
    /// The window is attended; drop pending notifications.
    Attended,
    /// The conversations with unread messages, sorted. A conversation that left the list was
    /// read, here or on another device.
    Unread(Arc<[ConvId]>),
}

/// The UI side's handle to the notifier thread.
#[derive(Clone)]
pub struct Notifier {
    tx: Sender<Msg>,
}

impl Notifier {
    /// Starts the notifier thread.
    pub fn spawn(
        settings: SharedSettings,
        limits: CoalesceLimits,
        toaster: impl Toaster,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("zalor-notify".into())
            .spawn(move || run(&rx, &settings, Coalescer::new(limits), toaster))?;
        Ok(Self { tx })
    }

    pub fn notice(&self, notice: MessageNotice, status: &ShellStatus) {
        let _ = self.tx.send(Msg::Notice(notice, status.clone()));
    }

    pub fn attended(&self) {
        let _ = self.tx.send(Msg::Attended);
    }

    /// Reports which conversations have unread messages now.
    pub fn unread(&self, convs: Arc<[ConvId]>) {
        let _ = self.tx.send(Msg::Unread(convs));
    }
}

impl NoticeSink for Notifier {
    fn message_arrived(&mut self, notice: MessageNotice, status: &ShellStatus) {
        self.notice(notice, status);
    }

    /// Calls are shown whether or not the window is looked at (the call bar is in the window
    /// too), as long as notifications are on.
    fn call(&mut self, notice: CallNotice, _status: &ShellStatus) {
        let _ = self.tx.send(Msg::Call(notice));
    }

    fn call_tone(&mut self, tone: Option<CallTone>) {
        let _ = self.tx.send(Msg::Tone(tone));
    }
}

/// The conversations in `before` that are not in `now` (both sorted): the ones that were read.
pub fn newly_read(before: &[ConvId], now: &[ConvId]) -> Vec<ConvId> {
    before
        .iter()
        .filter(|c| now.binary_search(c).is_err())
        .cloned()
        .collect()
}

fn run(
    rx: &Receiver<Msg>,
    settings: &SharedSettings,
    mut coalescer: Coalescer,
    mut toaster: impl Toaster,
) {
    let mut unread: Arc<[ConvId]> = Arc::from([]);
    loop {
        let msg = match coalescer.next_deadline() {
            Some(deadline) => {
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            None => match rx.recv() {
                Ok(msg) => Some(msg),
                Err(_) => return,
            },
        };
        let settings = settings.get();
        let now = Instant::now();
        let toasts = match msg {
            Some(Msg::Notice(notice, status))
                if should_notify(&settings, &status, &notice.conv)
                    && notice_allowed(&settings, &notice, Clock::now())
                    && !silenced_by_system(&settings) =>
            {
                coalescer.push(notice, now)
            }
            Some(Msg::Attended) => {
                coalescer.clear();
                Vec::new()
            }
            Some(Msg::Unread(convs)) => {
                let read = newly_read(&unread, &convs);
                unread = convs;
                if !read.is_empty() {
                    coalescer.forget(&read);
                    toaster.close_read(&read);
                }
                coalescer.poll(now)
            }
            Some(Msg::Call(notice)) => {
                if call_allowed(&settings, &notice, Clock::now()) {
                    toaster.call(&notice);
                }
                coalescer.poll(now)
            }
            Some(Msg::Tone(tone)) => {
                toaster.ring(tone.and_then(|t| tone_allowed(&settings, &t, Clock::now())));
                coalescer.poll(now)
            }
            Some(Msg::Notice(..)) | None => coalescer.poll(now),
        };
        if !settings.notifications {
            coalescer.clear();
            continue;
        }
        if !toasts.is_empty() && settings.notify_sound {
            toaster.sound();
        }
        for toast in &toasts {
            let options = ShowOptions {
                preview: preview_for(&settings, toast),
                sound: settings.notify_sound,
            };
            toaster.show(toast, options);
        }
    }
}

/// Whether `toast` may show the message text: previews are on, and on for its kind of chat.
fn preview_for(settings: &Settings, toast: &Toast) -> bool {
    settings.show_preview
        && match toast {
            Toast::Conversation { latest, .. } if latest.group => settings.preview_groups,
            Toast::Conversation { .. } => settings.preview_direct,
            Toast::Summary { .. } => true,
        }
}

/// Escapes `text` for a server that renders the body as markup (`body-markup`).
pub fn escape_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// The notifications zalor has on screen: which conversation each belongs to, so a new message
/// replaces its notification, a reply finds its conversation and a read conversation's
/// notification can be closed. Shared with the threads that wait for clicks and replies.
#[derive(Debug, Default)]
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
struct Shown {
    by_conv: HashMap<ConvId, u32>,
    by_id: HashMap<u32, ConvId>,
}

#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
impl Shown {
    fn insert(&mut self, conv: ConvId, id: u32) {
        if let Some(old) = self.by_conv.insert(conv.clone(), id) {
            self.by_id.remove(&old);
        }
        self.by_id.insert(id, conv);
    }

    /// Forgets notification `id` (closed by anyone).
    fn remove_id(&mut self, id: u32) {
        if let Some(conv) = self.by_id.remove(&id)
            && self.by_conv.get(&conv) == Some(&id)
        {
            self.by_conv.remove(&conv);
        }
    }

    /// Forgets the notification of `conv` and returns its id.
    fn take_conv(&mut self, conv: &ConvId) -> Option<u32> {
        let id = self.by_conv.remove(conv)?;
        self.by_id.remove(&id);
        Some(id)
    }
}

type SharedShown = Arc<Mutex<Shown>>;

#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn lock(shown: &SharedShown) -> std::sync::MutexGuard<'_, Shown> {
    shown.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`Toaster`] over notify-rust.
pub struct SystemToaster {
    /// Where notification clicks, buttons and replies go (XDG only).
    #[cfg(all(unix, not(target_os = "macos")))]
    shell: ShellSender,
    /// The notification shown for each conversation (XDG only).
    #[cfg(all(unix, not(target_os = "macos")))]
    shown: SharedShown,
    /// The notification shown for each ringing call, to replace it when it stops (XDG only).
    #[cfg(all(unix, not(target_os = "macos")))]
    calls: HashMap<u32, u32>,
    /// What the notification server supports, asked on the first notification (XDG only).
    #[cfg(all(unix, not(target_os = "macos")))]
    caps: Option<Caps>,
    /// Closes notifications and hears inline replies (XDG only), connected on first use.
    #[cfg(all(unix, not(target_os = "macos")))]
    bus: Option<crate::dbus_extras::Bus>,
    /// Activation tokens of clicked notifications (XDG only), filled by the bus listener.
    #[cfg(all(unix, not(target_os = "macos")))]
    tokens: Arc<crate::dbus_extras::TokenBook>,
    /// Log a missing notification daemon once, not for every message.
    warned: bool,
    /// The notification sound, if its file could be written.
    chime: Option<crate::sound::Chime>,
    /// The call tones.
    ringer: Option<Ringer>,
}

impl SystemToaster {
    pub fn new(shell: ShellSender) -> Self {
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        drop(shell);
        Self {
            #[cfg(all(unix, not(target_os = "macos")))]
            shell,
            #[cfg(all(unix, not(target_os = "macos")))]
            shown: SharedShown::default(),
            #[cfg(all(unix, not(target_os = "macos")))]
            calls: HashMap::new(),
            #[cfg(all(unix, not(target_os = "macos")))]
            caps: None,
            #[cfg(all(unix, not(target_os = "macos")))]
            bus: None,
            #[cfg(all(unix, not(target_os = "macos")))]
            tokens: Arc::default(),
            warned: false,
            chime: None,
            ringer: None,
        }
    }

    /// Plays the notification sound ourselves when the server does not (the server's own is
    /// switched off in that case, so there is one sound, and none when the setting is off).
    #[must_use]
    pub fn with_chime(mut self, chime: Option<crate::sound::Chime>) -> Self {
        self.chime = chime;
        self
    }

    /// Plays ringtone and ringback for calls.
    #[must_use]
    pub fn with_ringer(mut self, ringer: Option<Ringer>) -> Self {
        self.ringer = ringer;
        self
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
impl SystemToaster {
    /// What the server supports. Asked once; a server that cannot be asked gets the default
    /// action only.
    fn caps(&mut self) -> Caps {
        *self.caps.get_or_insert_with(|| {
            let caps = crate::dbus_extras::capabilities();
            log::debug!("notification server capabilities: {caps:?}");
            caps.unwrap_or_else(Caps::unknown)
        })
    }

    /// The session bus handle, with the inline-reply listener started on the first connect.
    fn bus(&mut self) -> Option<&crate::dbus_extras::Bus> {
        if self.bus.is_none() {
            let bus = crate::dbus_extras::Bus::session()?;
            bus.listen_tokens(Arc::clone(&self.tokens));
            if self.caps().inline_reply {
                let (shell, shown) = (self.shell.clone(), self.shown.clone());
                bus.listen_replies(move |id, text| {
                    let text = text.trim().to_owned();
                    let conv = lock(&shown).by_id.get(&id).cloned();
                    if let Some(conv) = conv
                        && !text.is_empty()
                    {
                        shell.send(zalor_ui::ShellRequest::Reply { conv, text });
                    }
                });
            }
            self.bus = Some(bus);
        }
        self.bus.as_ref()
    }
}

impl Toaster for SystemToaster {
    fn ring(&mut self, tone: Option<Tone>) {
        if let Some(ringer) = &mut self.ringer {
            ringer.set(tone);
        }
    }

    fn sound(&mut self) {
        #[cfg(all(unix, not(target_os = "macos")))]
        if self.caps().sound {
            // The server plays the `sound-name` hint.
            return;
        }
        if let Some(chime) = &self.chime {
            chime.play();
        }
    }

    fn close_read(&mut self, convs: &[ConvId]) {
        #[cfg(all(unix, not(target_os = "macos")))]
        for conv in convs {
            let id = lock(&self.shown).take_conv(conv);
            if let Some(id) = id
                && let Some(bus) = self.bus()
            {
                bus.close(id);
            }
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let _ = convs;
    }

    fn show(&mut self, toast: &Toast, options: ShowOptions) {
        let (summary, body) = toast.content(options.preview);
        #[cfg(all(unix, not(target_os = "macos")))]
        let caps = self.caps();
        #[cfg(all(unix, not(target_os = "macos")))]
        let body = if caps.markup {
            escape_markup(&body)
        } else {
            body
        };
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let _ = options.sound;
        let mut n = notify_rust::Notification::new();
        n.appname("zalor").summary(&summary).body(&body);
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            n.icon(DESKTOP_ENTRY)
                .hint(notify_rust::Hint::DesktopEntry(DESKTOP_ENTRY.into()))
                .hint(notify_rust::Hint::Category("im.received".into()));
            if options.sound && caps.sound {
                n.hint(notify_rust::Hint::SoundName("message-new-instant".into()));
            } else {
                // zalor plays (or withholds) the sound itself.
                n.hint(notify_rust::Hint::SuppressSound(true));
            }
            // Locked: no picture, no mark-as-read or inline reply.
            let locked = zalor_ui::app_lock_ui::is_locked();
            if !locked
                && let Some(path) = toast
                    .avatar_url()
                    .and_then(crate::real::cached_picture_path)
            {
                n.hint(notify_rust::Hint::ImagePath(
                    path.to_string_lossy().into_owned(),
                ));
            }
            n.action("default", t("notify.open"));
            if let Some(conv) = toast.conv() {
                // Servers that coalesce by this key (mako, notify-osd) replace in place too.
                n.hint(notify_rust::Hint::Custom(
                    "x-canonical-private-synchronous".into(),
                    conv.as_str().to_owned(),
                ));
                if !toast.is_request() && !toast.is_private() && !locked {
                    if caps.actions {
                        n.action(ACTION_MARK_READ, t("notify.mark_read"));
                    }
                    if caps.inline_reply {
                        let name = toast.reply_target().unwrap_or_default();
                        n.action(ACTION_REPLY, t("notify.reply"))
                            .hint(notify_rust::Hint::Custom(
                                "x-kde-reply-placeholder-text".into(),
                                tf("notify.reply_placeholder", &[("name", name)]),
                            ));
                    }
                }
                if let Some(id) = lock(&self.shown).by_conv.get(conv) {
                    n.id(*id);
                }
            }
        }
        match n.show() {
            Ok(handle) => {
                self.warned = false;
                log::debug!("notification shown for {:?}", toast.conv());
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    self.watch(toast.conv().cloned(), handle);
                    // Starts listening for inline replies before the first one can arrive.
                    let _ = self.bus();
                }
                #[cfg(not(all(unix, not(target_os = "macos"))))]
                drop(handle);
            }
            Err(e) if !self.warned => {
                self.warned = true;
                log::warn!("cannot show a notification (no notification daemon?): {e}");
            }
            Err(e) => log::debug!("cannot show a notification: {e}"),
        }
    }

    fn call(&mut self, notice: &CallNotice) {
        let (summary, body) = call_content(notice);
        let mut n = notify_rust::Notification::new();
        n.appname("zalor").summary(&summary).body(&body);
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            n.icon("call-start")
                .hint(notify_rust::Hint::DesktopEntry(DESKTOP_ENTRY.into()))
                .hint(notify_rust::Hint::Category("im".into()));
            match notice {
                CallNotice::Incoming { .. } => {
                    n.urgency(notify_rust::Urgency::Critical)
                        .hint(notify_rust::Hint::Resident(true))
                        .timeout(notify_rust::Timeout::Never)
                        .action("default", t("notify.open"))
                        .action("accept", t("call.accept"))
                        .action("decline", t("call.decline"));
                }
                CallNotice::Over { call_id, .. } => {
                    // Only replaces the ringing notification; no new one for an ended call.
                    let Some(id) = self.calls.remove(call_id) else {
                        return;
                    };
                    n.id(id).timeout(notify_rust::Timeout::Milliseconds(5_000));
                }
            }
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        if matches!(notice, CallNotice::Over { .. }) {
            return;
        }
        match n.show() {
            Ok(handle) => {
                log::debug!("call notification shown: {notice:?}");
                #[cfg(all(unix, not(target_os = "macos")))]
                if let CallNotice::Incoming { call_id, conv, .. } = notice {
                    self.calls.insert(*call_id, handle.id());
                    self.watch_call(*call_id, conv.clone(), handle);
                }
                #[cfg(not(all(unix, not(target_os = "macos"))))]
                drop(handle);
            }
            Err(e) => log::warn!("cannot show the call notification: {e}"),
        }
    }
}

/// The `.desktop` file's id (packaging/linux), also the window's app id.
pub const DESKTOP_ENTRY: &str = "io.github.tnowad.Zalor";

/// Action ids. `inline-reply` is the name servers know for the reply field.
#[cfg(all(unix, not(target_os = "macos")))]
const ACTION_MARK_READ: &str = "mark-read";
/// How long a click waits for its `ActivationToken` signal, which the server sends just before.
#[cfg(all(unix, not(target_os = "macos")))]
const TOKEN_WAIT: Duration = Duration::from_millis(250);

#[cfg(all(unix, not(target_os = "macos")))]
const ACTION_REPLY: &str = "inline-reply";

#[cfg(all(unix, not(target_os = "macos")))]
impl SystemToaster {
    /// Waits for Accept, Decline or a click on a call notification.
    fn watch_call(&self, call_id: u32, conv: ConvId, handle: notify_rust::NotificationHandle) {
        let shell = self.shell.clone();
        let tokens = Arc::clone(&self.tokens);
        let id = handle.id();
        let spawned = thread::Builder::new()
            .name("zalor-call-wait".into())
            .spawn(move || {
                handle.wait_for_action(|action| {
                    let request = match action {
                        "accept" => zalor_ui::ShellRequest::AnswerCall { call_id },
                        "decline" => zalor_ui::ShellRequest::DeclineCall { call_id },
                        "default" => zalor_ui::ShellRequest::OpenConversation(conv),
                        _ => return,
                    };
                    let token = match request {
                        zalor_ui::ShellRequest::DeclineCall { .. } => None,
                        _ => tokens.take_wait(id, TOKEN_WAIT),
                    };
                    shell.send_activated(token, request);
                });
            });
        if let Err(e) = spawned {
            log::debug!("cannot wait for call notification actions: {e}");
        }
    }

    /// Waits for a click or button on its own thread. A replaced notification keeps its id, so
    /// the thread already waiting for that id covers the new content too; when the notification
    /// is closed the thread forgets it, so the next one for the conversation gets a new waiter.
    fn watch(&mut self, conv: Option<ConvId>, handle: notify_rust::NotificationHandle) {
        let id = handle.id();
        if let Some(conv) = &conv {
            let mut shown = lock(&self.shown);
            if shown.by_conv.get(conv) == Some(&id) {
                return;
            }
            shown.insert(conv.clone(), id);
        }
        let shell = self.shell.clone();
        let shown = self.shown.clone();
        let tokens = Arc::clone(&self.tokens);
        let spawned = thread::Builder::new()
            .name("zalor-notify-wait".into())
            .spawn(move || {
                handle.wait_for_action(|action| {
                    let request = match (action, conv.clone()) {
                        ("__closed", _) => {
                            lock(&shown).remove_id(id);
                            return;
                        }
                        (ACTION_MARK_READ, Some(conv)) => zalor_ui::ShellRequest::MarkRead(conv),
                        // The typed text arrives as the NotificationReplied signal.
                        (ACTION_REPLY, _) => return,
                        (_, Some(conv)) => zalor_ui::ShellRequest::OpenConversation(conv),
                        (_, None) => zalor_ui::ShellRequest::Show,
                    };
                    // The click brings the window up: the server's token lets it take focus.
                    let token = matches!(
                        request,
                        zalor_ui::ShellRequest::OpenConversation(_) | zalor_ui::ShellRequest::Show
                    )
                    .then(|| tokens.take_wait(id, TOKEN_WAIT))
                    .flatten();
                    shell.send_activated(token, request);
                });
            });
        if let Err(e) = spawned {
            log::debug!("cannot wait for notification clicks: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use zalor_model::Timestamp;

    use super::*;

    fn notice(conv: &str, text: &str) -> MessageNotice {
        MessageNotice {
            conv: ConvId::new(conv),
            conv_name: format!("Nhóm {conv}"),
            group: conv.starts_with('g'),
            sender_name: "Lan".into(),
            preview: text.into(),
            ts: Timestamp(0),
            request: false,
            mention: false,
            everyone: false,
            reminder: false,
            avatar_url: None,
            kind: NoticeKind::Message,
            private: false,
        }
    }

    #[test]
    fn a_muted_chat_lets_through_only_its_chosen_exceptions() {
        let mut settings = Settings::default();
        settings.mutes.mute("g1", i64::MAX);
        let clock = Clock {
            now_ms: 0,
            minute_of_day: 0,
        };
        let me = MessageNotice {
            mention: true,
            ..notice("g1", "@me")
        };
        let all = MessageNotice {
            everyone: true,
            ..me.clone()
        };
        let reminder = MessageNotice {
            reminder: true,
            ..notice("g1", "họp")
        };
        let allowed = |s: &Settings| [&me, &all, &reminder].map(|n| notice_allowed(s, n, clock));
        assert_eq!(allowed(&settings), [true, true, false]);
        settings.mute_exceptions.insert(
            "g1".into(),
            zalor_ui::MuteExceptions {
                me: true,
                all: false,
                reminders: true,
            },
        );
        assert_eq!(allowed(&settings), [true, false, true]);
    }

    #[test]
    fn a_hidden_chat_is_announced_without_who_or_what() {
        let toast = Toast::Conversation {
            latest: MessageNotice {
                private: true,
                ..notice("d1", "mật khẩu là 1234")
            },
            count: 2,
        };
        for preview in [true, false] {
            assert_eq!(
                toast.content(preview),
                ("Zalo".into(), "You have a new message".into())
            );
        }
        assert!(toast.is_private());
    }

    fn limits() -> CoalesceLimits {
        CoalesceLimits {
            per_conversation: Duration::from_secs(5),
            burst: 3,
            window: Duration::from_secs(10),
        }
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn burst_in_one_conversation_is_coalesced() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        let first = c.push(notice("g1", "một"), t0);
        assert_eq!(
            first,
            [Toast::Conversation {
                latest: notice("g1", "một"),
                count: 1
            }]
        );
        assert!(c.push(notice("g1", "hai"), t0 + secs(1)).is_empty());
        assert!(c.push(notice("g1", "ba"), t0 + secs(2)).is_empty());
        assert_eq!(c.next_deadline(), Some(t0 + secs(5)));
        assert!(c.poll(t0 + secs(4)).is_empty());
        assert_eq!(
            c.poll(t0 + secs(5)),
            [Toast::Conversation {
                latest: notice("g1", "ba"),
                count: 2
            }]
        );
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn many_conversations_become_a_summary() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        // Three conversations use up the burst budget.
        for conv in ["d1", "d2", "d3"] {
            assert_eq!(c.push(notice(conv, "hi"), t0).len(), 1);
        }
        // Two more wait for the budget.
        assert!(c.push(notice("d4", "hi"), t0 + secs(1)).is_empty());
        assert!(c.push(notice("d5", "hi"), t0 + secs(1)).is_empty());
        assert!(c.push(notice("d5", "again"), t0 + secs(2)).is_empty());
        assert_eq!(c.next_deadline(), Some(t0 + secs(10)));
        assert_eq!(
            c.poll(t0 + secs(10)),
            [
                Toast::Conversation {
                    latest: notice("d4", "hi"),
                    count: 1
                },
                Toast::Conversation {
                    latest: notice("d5", "again"),
                    count: 2
                },
            ]
        );
    }

    #[test]
    fn over_budget_due_conversations_merge() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(CoalesceLimits {
            burst: 2,
            ..limits()
        });
        assert_eq!(c.push(notice("d1", "a"), t0).len(), 1);
        assert_eq!(c.push(notice("d2", "b"), t0).len(), 1);
        for conv in ["d3", "d4", "d5"] {
            assert!(c.push(notice(conv, "x"), t0 + secs(1)).is_empty());
        }
        assert_eq!(
            c.poll(t0 + secs(10)),
            [Toast::Summary {
                messages: 3,
                conversations: 3
            }]
        );
    }

    #[test]
    fn attending_drops_pending() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        c.push(notice("g1", "a"), t0);
        c.push(notice("g1", "b"), t0);
        c.clear();
        assert!(c.poll(t0 + secs(6)).is_empty());
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn direct_and_group_chats_have_their_own_switches() {
        let direct = notice("d", "hi");
        let group = MessageNotice {
            group: true,
            ..notice("g", "hi")
        };
        let toast = |n: &MessageNotice| Toast::Conversation {
            latest: n.clone(),
            count: 1,
        };
        let mut s = Settings {
            preview_groups: false,
            ..Settings::default()
        };
        assert!(preview_for(&s, &toast(&direct)) && !preview_for(&s, &toast(&group)));
        s.show_preview = false;
        assert!(!preview_for(&s, &toast(&direct)));
        s.notify_groups = false;
        assert!(notice_allowed(&s, &direct, NOON) && !notice_allowed(&s, &group, NOON));
        s.notify_direct = false;
        assert!(!notice_allowed(&s, &direct, NOON));
        let request = MessageNotice {
            request: true,
            ..direct
        };
        assert!(notice_allowed(&s, &request, NOON));
    }

    #[test]
    fn reactions_and_birthdays_have_switches_and_need_no_preview() {
        let reaction = MessageNotice {
            kind: NoticeKind::Reaction,
            ..notice("d", "reacted 👍 to your message")
        };
        let birthday = MessageNotice {
            kind: NoticeKind::Birthday,
            ..notice("d", "Lan")
        };
        let mut s = Settings::default();
        assert!(notice_allowed(&s, &reaction, NOON) && notice_allowed(&s, &birthday, NOON));
        let toast = Toast::Conversation {
            latest: reaction.clone(),
            count: 1,
        };
        assert_eq!(toast.content(false).1, "reacted 👍 to your message");
        s.notify_reactions = false;
        s.notify_direct = false;
        assert!(!notice_allowed(&s, &reaction, NOON) && notice_allowed(&s, &birthday, NOON));
        s.notify_birthdays = false;
        assert!(!notice_allowed(&s, &birthday, NOON));
    }

    #[test]
    fn content_respects_preview_setting() {
        let group = Toast::Conversation {
            latest: notice("g1", "Ăn cơm chưa?"),
            count: 1,
        };
        assert_eq!(
            group.content(true),
            ("Lan (Nhóm g1)".into(), "Ăn cơm chưa?".into())
        );
        assert_eq!(
            group.content(false),
            ("Lan (Nhóm g1)".into(), "New message".into())
        );
        let direct = Toast::Conversation {
            latest: notice("d1", "chào"),
            count: 3,
        };
        assert_eq!(
            direct.content(true),
            ("Lan".into(), "3 new messages\nchào".into())
        );
        assert_eq!(
            direct.content(false),
            ("Lan".into(), "3 new messages".into())
        );
    }

    #[test]
    fn a_friend_request_toast_names_who_and_follows_the_settings() {
        let mut request = notice("u:7", "Chào bạn");
        request.sender_name = "Châu".into();
        request.request = true;
        let toast = Toast::Conversation {
            latest: request.clone(),
            count: 1,
        };
        assert_eq!(
            toast.content(true),
            ("New friend request".into(), "Châu: Chào bạn".into())
        );
        // Previews off: who, not what they wrote.
        assert_eq!(
            toast.content(false),
            ("New friend request".into(), "Châu".into())
        );
        // The same switches as a message: notifications on, window not looked at, not in the
        // do-not-disturb hours, chat not muted.
        let away = ShellStatus::default();
        let off = Settings {
            notifications: false,
            ..Settings::default()
        };
        assert!(should_notify(&Settings::default(), &away, &request.conv));
        assert!(!should_notify(&off, &away, &request.conv));
        let quiet = Settings {
            dnd: zalor_ui::DoNotDisturb {
                enabled: true,
                start_minute: 9 * 60,
                end_minute: 11 * 60,
            },
            ..Settings::default()
        };
        let at = |minute_of_day| Clock {
            now_ms: 0,
            minute_of_day,
        };
        assert!(!notice_allowed(&quiet, &request, at(10 * 60)));
        assert!(notice_allowed(&quiet, &request, at(12 * 60)));
    }

    #[test]
    fn notify_only_when_unattended_and_enabled() {
        let on = Settings::default();
        let off = Settings {
            notifications: false,
            ..Settings::default()
        };
        let conv = ConvId::new("u1");
        let mut status = ShellStatus {
            visible: true,
            focused: true,
            active: Some(conv.clone()),
            ..ShellStatus::default()
        };
        assert!(!should_notify(&on, &status, &conv), "looking at it");
        status.focused = false;
        assert!(should_notify(&on, &status, &conv));
        assert!(!should_notify(&off, &status, &conv));
        status.focused = true;
        status.visible = false;
        assert!(should_notify(&on, &status, &conv));
    }

    #[test]
    fn only_the_open_focused_conversation_is_suppressed() {
        let on = Settings::default();
        let open = ConvId::new("u1");
        let other = ConvId::new("u2");
        let status = ShellStatus {
            visible: true,
            focused: true,
            active: Some(open.clone()),
            ..ShellStatus::default()
        };
        assert!(!should_notify(&on, &status, &open));
        // The official client still notifies for another chat while its window has focus.
        assert!(should_notify(&on, &status, &other));
        // Open but the window is not focused: notify.
        let blurred = ShellStatus {
            focused: false,
            ..status
        };
        assert!(should_notify(&on, &blurred, &open));
    }

    fn muted(conv: &str) -> Settings {
        let mut settings = Settings::default();
        settings.mutes.mute(conv, zalor_ui::mute::FOREVER);
        settings
    }

    const NOON: Clock = Clock {
        now_ms: 1_000,
        minute_of_day: 12 * 60,
    };

    #[test]
    fn a_muted_conversation_is_silent_until_the_mute_ends() {
        let mut n = notice("g1", "hi");
        let mut settings = Settings::default();
        settings.mutes.mute("g1", 5_000);
        assert!(!notice_allowed(&settings, &n, NOON));
        let later = Clock {
            now_ms: 5_000,
            ..NOON
        };
        assert!(notice_allowed(&settings, &n, later), "mute-until passed");
        n.conv = ConvId::new("g2");
        assert!(notice_allowed(&settings, &n, NOON), "another chat");
    }

    #[test]
    fn a_timed_do_not_disturb_silences_messages_but_not_calls() {
        let clock = Clock {
            now_ms: 1_000,
            minute_of_day: 12 * 60,
        };
        let mut settings = Settings::default();
        assert!(notice_allowed(&settings, &notice("c", "hi"), clock));
        settings.dnd_until_ms = 2_000;
        assert!(!notice_allowed(&settings, &notice("c", "hi"), clock));
        let later = Clock {
            now_ms: 2_000,
            ..clock
        };
        assert!(
            notice_allowed(&settings, &notice("c", "hi"), later),
            "it ended"
        );
        settings.dnd_until_ms = zalor_ui::mute::FOREVER;
        assert!(!notice_allowed(&settings, &notice("c", "hi"), later));
        let ring = CallNotice::Incoming {
            call_id: 1,
            conv: ConvId::new("u:1"),
            peer_name: "x".into(),
            video: false,
            group: false,
        };
        assert!(call_allowed(&settings, &ring, clock), "calls keep ringing");
    }

    #[test]
    fn busy_mode_silences_message_notifications() {
        // `getCurrentMode() !== USER_MODE.BUSY` guards both the notification and its sound in
        // the official client.
        let conv = ConvId::new("u:1");
        let settings = Settings::default();
        let status = ShellStatus::default();
        assert!(should_notify(&settings, &status, &conv));
        let busy = ShellStatus {
            busy: true,
            ..ShellStatus::default()
        };
        assert!(!should_notify(&settings, &busy, &conv));
    }

    #[test]
    fn the_system_dnd_only_counts_when_followed() {
        let mut settings = Settings::default();
        assert!(settings.follow_system_dnd, "on by default");
        // The desktop's state is process-wide and false in tests.
        assert!(!silenced_by_system(&settings));
        settings.follow_system_dnd = false;
        assert!(!silenced_by_system(&settings));
    }

    #[test]
    fn a_mention_breaks_a_mute_unless_switched_off() {
        let mut n = notice("g1", "@Tôi hi");
        let settings = muted("g1");
        assert!(!notice_allowed(&settings, &n, NOON));
        n.mention = true;
        assert!(notice_allowed(&settings, &n, NOON));
        let strict = Settings {
            notify_muted_mentions: false,
            ..settings
        };
        assert!(!notice_allowed(&strict, &n, NOON));
        // Do-not-disturb still wins over a mention.
        let quiet = Settings {
            dnd: zalor_ui::DoNotDisturb {
                enabled: true,
                start_minute: 11 * 60,
                end_minute: 13 * 60,
            },
            ..muted("g1")
        };
        assert!(!notice_allowed(&quiet, &n, NOON));
    }

    #[test]
    fn a_mention_in_a_burst_is_kept_by_the_coalescer() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        c.push(notice("g1", "một"), t0);
        let mut mention = notice("g1", "hai");
        mention.mention = true;
        assert!(c.push(mention, t0 + secs(1)).is_empty());
        assert!(c.push(notice("g1", "ba"), t0 + secs(2)).is_empty());
        let toasts = c.poll(t0 + secs(5));
        assert!(matches!(
            &toasts[..],
            [Toast::Conversation { latest, count: 2 }] if latest.mention
        ));
    }

    #[test]
    fn read_conversations_are_dropped_from_the_pending_burst() {
        let t0 = Instant::now();
        let mut c = Coalescer::new(limits());
        c.push(notice("g1", "một"), t0);
        c.push(notice("g1", "hai"), t0 + secs(1));
        c.forget(&[ConvId::new("g1")]);
        assert!(c.poll(t0 + secs(6)).is_empty());
        assert_eq!(c.next_deadline(), None);
    }

    #[test]
    fn newly_read_finds_the_conversations_that_left_the_unread_list() {
        let ids = |v: &[&str]| v.iter().map(|s| ConvId::new(*s)).collect::<Vec<_>>();
        let before = ids(&["a", "b", "c"]);
        let now = ids(&["b"]);
        assert_eq!(newly_read(&before, &now), ids(&["a", "c"]));
        assert!(
            newly_read(&now, &before).is_empty(),
            "new unread is not read"
        );
    }

    #[test]
    fn a_group_toast_names_sender_and_group_and_redacts_the_preview() {
        let toast = Toast::Conversation {
            latest: notice("g1", "Ăn cơm chưa?"),
            count: 1,
        };
        zalor_ui::i18n::with_lang(zalor_ui::i18n::Lang::En, || {
            assert_eq!(
                toast.content(true),
                ("Lan (Nhóm g1)".to_owned(), "Ăn cơm chưa?".to_owned())
            );
            // Privacy: no text in the body, but the title still says who and where.
            assert_eq!(
                toast.content(false),
                ("Lan (Nhóm g1)".to_owned(), "New message".to_owned())
            );
            let mut m = notice("g1", "secret @Tôi");
            m.mention = true;
            let toast = Toast::Conversation {
                latest: m,
                count: 1,
            };
            assert_eq!(toast.content(false).1, "mentioned you");
            assert!(!toast.content(false).1.contains("secret"));
        });
        // 1-1: just the sender.
        let direct = Toast::Conversation {
            latest: notice("d1", "hi"),
            count: 1,
        };
        assert_eq!(direct.content(true).0, "Lan");
    }

    #[test]
    fn markup_is_escaped_for_servers_that_render_it() {
        assert_eq!(
            escape_markup("a < b & <b>c</b>"),
            "a &lt; b &amp; &lt;b&gt;c&lt;/b&gt;"
        );
        assert_eq!(escape_markup("Ăn cơm"), "Ăn cơm");
    }

    #[test]
    fn the_shown_map_gives_each_conversation_one_id() {
        let mut shown = Shown::default();
        let (a, b) = (ConvId::new("a"), ConvId::new("b"));
        shown.insert(a.clone(), 7);
        shown.insert(b.clone(), 8);
        assert_eq!(
            shown.by_id.get(&7),
            Some(&a),
            "a reply finds its conversation"
        );
        // A replaced notification may get a new id: the old one is forgotten.
        shown.insert(a.clone(), 9);
        assert_eq!(shown.by_id.get(&7), None);
        assert_eq!(shown.by_conv.get(&a), Some(&9));
        // Closing by the user forgets it, so the next one is a fresh notification.
        shown.remove_id(9);
        assert_eq!(shown.by_conv.get(&a), None);
        // Reading closes by conversation and hands back the id to close.
        assert_eq!(shown.take_conv(&b), Some(8));
        assert_eq!(shown.take_conv(&b), None);
        assert!(shown.by_id.is_empty());
    }

    /// Shows a real notification on the session bus, then takes it away as if it were read.
    /// `cargo test -p zalor live_notification -- --ignored --nocapture`
    #[test]
    #[ignore = "talks to the session's notification daemon"]
    fn live_notification_smoke() {
        let (shell, _requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        let mut toaster = SystemToaster::new(shell);
        let mut latest = notice("g1", "Ăn cơm chưa? <b>&</b>");
        latest.mention = true;
        let toast = Toast::Conversation { latest, count: 1 };
        let options = ShowOptions {
            preview: true,
            sound: false,
        };
        toaster.show(&toast, options);
        thread::sleep(Duration::from_secs(3));
        // The same conversation again replaces it.
        toaster.show(&toast, options);
        thread::sleep(Duration::from_secs(3));
        toaster.close_read(&[ConvId::new("g1")]);
        thread::sleep(Duration::from_secs(1));
    }

    #[test]
    fn a_muted_caller_neither_rings_nor_notifies() {
        let clock = Clock::now();
        let mut settings = Settings::default();
        settings.muted_callers.insert("u:7".to_owned());
        for (conv, allowed) in [("u:7", false), ("u:8", true)] {
            let conv = ConvId::new(conv);
            let notice = CallNotice::Incoming {
                call_id: 1,
                conv: conv.clone(),
                peer_name: "A".to_owned(),
                video: false,
                group: false,
            };
            assert_eq!(call_allowed(&settings, &notice, clock), allowed);
            let tone = CallTone::Ringtone { conv, group: false };
            assert_eq!(tone_allowed(&settings, &tone, clock).is_some(), allowed);
        }
    }

    #[test]
    fn call_tones_follow_the_settings() {
        let clock = Clock::now();
        let ring = CallTone::Ringtone {
            conv: ConvId::new("g1"),
            group: true,
        };
        let mut settings = Settings::default();
        assert_eq!(tone_allowed(&settings, &ring, clock), Some(Tone::Ringtone));
        settings.notify_sound = false;
        assert_eq!(tone_allowed(&settings, &ring, clock), None);
        // Our own call's ringback is call audio, not a notification.
        assert_eq!(
            tone_allowed(&settings, &CallTone::Ringback, clock),
            Some(Tone::Ringback)
        );
    }

    #[test]
    fn the_notifier_closes_what_was_read() {
        #[derive(Clone, Default)]
        struct Closer(Arc<Mutex<Vec<ConvId>>>);
        impl Toaster for Closer {
            fn show(&mut self, _: &Toast, _: ShowOptions) {}
            fn close_read(&mut self, convs: &[ConvId]) {
                self.0.lock().unwrap().extend_from_slice(convs);
            }
            fn call(&mut self, _: &CallNotice) {}
        }
        let settings = SharedSettings::new(Settings::default(), None);
        let closer = Closer::default();
        let notifier = Notifier::spawn(settings, limits(), closer.clone()).unwrap();
        let ids = |v: &[&str]| -> Arc<[ConvId]> { v.iter().map(|s| ConvId::new(*s)).collect() };
        notifier.unread(ids(&["a", "b"]));
        notifier.unread(ids(&["b"]));
        wait_for(|| !closer.0.lock().unwrap().is_empty());
        assert_eq!(*closer.0.lock().unwrap(), [ConvId::new("a")]);
    }

    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<(String, String)>>>);

    impl Toaster for Recorder {
        fn show(&mut self, toast: &Toast, options: ShowOptions) {
            self.0.lock().unwrap().push(toast.content(options.preview));
        }

        fn call(&mut self, notice: &CallNotice) {
            self.0.lock().unwrap().push(call_content(notice));
        }
    }

    #[test]
    fn calls_are_shown_even_when_attended() {
        let settings = SharedSettings::new(Settings::default(), None);
        let recorder = Recorder::default();
        let mut notifier = Notifier::spawn(settings.clone(), limits(), recorder.clone()).unwrap();
        let attended = ShellStatus {
            visible: true,
            focused: true,
            ..ShellStatus::default()
        };
        NoticeSink::call(
            &mut notifier,
            CallNotice::Incoming {
                call_id: 1,
                conv: ConvId::new("u:1"),
                peer_name: "Lan".into(),
                video: false,
                group: false,
            },
            &attended,
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while recorder.0.lock().unwrap().is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [("Lan".to_owned(), "Incoming call · zalor".to_owned())]
        );
    }

    #[test]
    fn notifier_thread_shows_and_coalesces() {
        let settings = SharedSettings::new(
            Settings {
                show_preview: false,
                ..Settings::default()
            },
            None,
        );
        let recorder = Recorder::default();
        let notifier = Notifier::spawn(
            settings.clone(),
            CoalesceLimits {
                per_conversation: Duration::from_millis(200),
                ..limits()
            },
            recorder.clone(),
        )
        .unwrap();
        let hidden = ShellStatus::default();
        let attended = ShellStatus {
            visible: true,
            focused: true,
            active: Some(ConvId::new("g1")),
            ..ShellStatus::default()
        };
        notifier.notice(notice("g1", "secret"), &attended);
        notifier.notice(notice("g1", "secret"), &hidden);
        notifier.notice(notice("g1", "secret"), &hidden);
        notifier.notice(notice("g1", "secret"), &hidden);
        let deadline = Instant::now() + Duration::from_secs(5);
        while recorder.0.lock().unwrap().len() < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [
                ("Lan (Nhóm g1)".to_owned(), "New message".to_owned()),
                ("Lan (Nhóm g1)".to_owned(), "2 new messages".to_owned()),
            ]
        );
    }

    fn at(hour: u16, minute: u16) -> Clock {
        Clock {
            now_ms: 1_000_000,
            minute_of_day: hour * 60 + minute,
        }
    }

    #[test]
    fn a_muted_conversation_does_not_notify_until_the_mute_ends() {
        let mut settings = Settings::default();
        let n = notice("g1", "hi");
        assert!(notice_allowed(&settings, &n, at(12, 0)));
        settings.mutes.mute("g1", 1_000_001);
        assert!(!notice_allowed(&settings, &n, at(12, 0)));
        // Only that conversation.
        assert!(notice_allowed(&settings, &notice("g2", "hi"), at(12, 0)));
        // After the end time it notifies again.
        let later = Clock {
            now_ms: 1_000_001,
            ..at(12, 0)
        };
        assert!(notice_allowed(&settings, &n, later));
        settings.mutes.mute("g1", zalor_ui::mute::FOREVER);
        assert!(!notice_allowed(&settings, &n, later));
    }

    #[test]
    fn do_not_disturb_hours_silence_messages() {
        let mut settings = Settings::default();
        let n = notice("d1", "hi");
        settings.dnd = zalor_ui::DoNotDisturb {
            enabled: true,
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        };
        assert!(!notice_allowed(&settings, &n, at(23, 30)));
        assert!(!notice_allowed(&settings, &n, at(3, 0)));
        assert!(notice_allowed(&settings, &n, at(7, 0)));
        assert!(notice_allowed(&settings, &n, at(15, 0)));
        settings.dnd.enabled = false;
        assert!(notice_allowed(&settings, &n, at(23, 30)));
    }

    #[test]
    fn hidden_previews_keep_the_text_out_of_the_notification() {
        let toast = Toast::Conversation {
            latest: notice("d1", "mật khẩu là 1234"),
            count: 1,
        };
        let (title, body) = toast.content(false);
        assert_eq!(title, "Lan");
        assert_eq!(body, "New message");
        assert!(!format!("{title}{body}").contains("1234"));
        let (_, shown) = toast.content(true);
        assert!(shown.contains("1234"));
    }

    #[test]
    fn notification_texts_follow_the_language() {
        use zalor_ui::Lang;
        let toast = Toast::Conversation {
            latest: notice("d1", "chào"),
            count: 3,
        };
        zalor_ui::i18n::with_lang(Lang::Vi, || {
            assert_eq!(
                toast.content(false),
                ("Lan".into(), "3 tin nhắn mới".into())
            );
            let one = Toast::Conversation {
                latest: notice("d1", "chào"),
                count: 1,
            };
            assert_eq!(one.content(false).1, "Tin nhắn mới");
            assert_eq!(
                Toast::Summary {
                    messages: 5,
                    conversations: 2
                }
                .content(true)
                .1,
                "5 tin nhắn mới trong 2 cuộc trò chuyện"
            );
            let call = CallNotice::Incoming {
                call_id: 1,
                conv: ConvId::new("u:1"),
                peer_name: "Lan".into(),
                video: true,
                group: false,
            };
            assert_eq!(call_content(&call).1, "Cuộc gọi video đến · zalor");
        });
    }

    #[derive(Clone, Default)]
    struct Counter {
        shown: Arc<Mutex<usize>>,
        sounds: Arc<Mutex<usize>>,
        calls: Arc<Mutex<usize>>,
    }

    impl Toaster for Counter {
        fn show(&mut self, _toast: &Toast, _options: ShowOptions) {
            *self.shown.lock().unwrap() += 1;
        }

        fn sound(&mut self) {
            *self.sounds.lock().unwrap() += 1;
        }

        fn call(&mut self, _notice: &CallNotice) {
            *self.calls.lock().unwrap() += 1;
        }
    }

    fn wait_for(what: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !what() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_notifier_obeys_sound_calls_and_mutes() {
        let mut stored = Settings::default();
        stored.mutes.mute("muted", zalor_ui::mute::FOREVER);
        let settings = SharedSettings::new(stored, None);
        let counter = Counter::default();
        let notifier = Notifier::spawn(settings.clone(), limits(), counter.clone()).unwrap();
        let away = ShellStatus::default();

        // A muted conversation: nothing.
        notifier.notice(notice("muted", "x"), &away);
        // Another: a toast with a sound.
        notifier.notice(notice("open", "x"), &away);
        wait_for(|| *counter.shown.lock().unwrap() == 1);
        assert_eq!(*counter.shown.lock().unwrap(), 1);
        assert_eq!(*counter.sounds.lock().unwrap(), 1);

        // Sound off: a toast without one.
        settings.update(|s| s.notify_sound = false);
        notifier.notice(notice("other", "x"), &away);
        wait_for(|| *counter.shown.lock().unwrap() == 2);
        assert_eq!(*counter.shown.lock().unwrap(), 2);
        assert_eq!(*counter.sounds.lock().unwrap(), 1);

        // Calls have their own switch. (Settings are read when a message is handled, so each
        // step waits for the notifier to get to it before the next change.)
        let settle = || thread::sleep(Duration::from_millis(150));
        let ring = CallNotice::Incoming {
            call_id: 7,
            conv: ConvId::new("u:1"),
            peer_name: "Lan".into(),
            video: false,
            group: false,
        };
        let mut sink = notifier.clone();
        NoticeSink::call(&mut sink, ring.clone(), &away);
        wait_for(|| *counter.calls.lock().unwrap() == 1);
        assert_eq!(*counter.calls.lock().unwrap(), 1);
        settings.update(|s| s.notify_calls = false);
        NoticeSink::call(&mut sink, ring.clone(), &away);
        settle();
        assert_eq!(*counter.calls.lock().unwrap(), 1, "calls switched off");
        settings.update(|s| {
            s.notify_calls = true;
            s.notifications = false;
        });
        NoticeSink::call(&mut sink, ring.clone(), &away);
        settle();
        assert_eq!(
            *counter.calls.lock().unwrap(),
            1,
            "notifications switched off"
        );
        settings.update(|s| s.notifications = true);
        NoticeSink::call(&mut sink, ring, &away);
        wait_for(|| *counter.calls.lock().unwrap() == 2);
        assert_eq!(*counter.calls.lock().unwrap(), 2);
    }

    /// A group call follows the call switch and its group's mute; a 1-1 call rings in a muted
    /// chat.
    #[test]
    fn group_calls_follow_the_call_switch_and_the_mute() {
        let clock = Clock {
            now_ms: 1_000,
            minute_of_day: 23 * 60,
        };
        let ring = |conv: &str, group| CallNotice::Incoming {
            call_id: 1,
            conv: ConvId::new(conv),
            peer_name: "Nhóm".into(),
            video: false,
            group,
        };
        let mut settings = Settings::default();
        settings.mutes.mute("g:muted", zalor_ui::mute::FOREVER);
        settings.mutes.mute("u:muted", zalor_ui::mute::FOREVER);
        settings.dnd.enabled = true;
        assert!(call_allowed(&settings, &ring("g:open", true), clock));
        assert!(!call_allowed(&settings, &ring("g:muted", true), clock));
        assert!(call_allowed(&settings, &ring("u:muted", false), clock));
        // A mute that ended no longer counts.
        settings.mutes.mute("g:was", 500);
        assert!(call_allowed(&settings, &ring("g:was", true), clock));
        let over = CallNotice::Over {
            call_id: 1,
            text: "x".into(),
        };
        assert!(call_allowed(&settings, &over, clock));
        settings.notify_calls = false;
        assert!(!call_allowed(&settings, &ring("g:open", true), clock));
        settings.notify_calls = true;
        settings.notifications = false;
        assert!(!call_allowed(&settings, &ring("g:open", true), clock));
        assert_eq!(
            zalor_ui::i18n::with_lang(zalor_ui::i18n::Lang::En, || call_content(&ring(
                "g:open", true
            ))),
            ("Nhóm".to_owned(), "Incoming group call · zalor".to_owned())
        );
    }
}
