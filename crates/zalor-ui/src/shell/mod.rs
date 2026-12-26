//! Hooks for desktop integration: tray, notifications, single instance and close-to-tray.
//!
//! The app crate implements [`DesktopHooks`] and talks back through a [`ShellSender`]. Neither
//! side exposes egui types, so the app crate does not depend on egui. The hooks run on the UI
//! (main) thread from [`eframe::App::logic`] of the root viewport, which runs whether or not the
//! window exists (see [`crate::launch`]). New-message notices do not go through the hooks: the
//! model thread hands them to a [`crate::NoticeSink`], so they never wait for a frame.

pub(crate) mod activation;
pub mod call_surface;
pub(crate) mod catch_up_notice;
pub mod chat_heads;
pub(crate) mod extra_notices;
pub mod home_view;
#[cfg(target_os = "android")]
pub mod jni_policy;
pub(crate) mod media_session;
pub mod mobile_notify;
pub mod mute;
pub mod notify_faces;
pub mod notify_rules;
#[cfg(any(target_os = "android", test))]
pub(crate) mod phone;
pub(crate) mod x11_map;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use zalor_model::{ConvId, IncomingMessage, MsgId, State, Timestamp, UserId};

use crate::model::SharedModel;
use crate::wiring::Waker;

/// What a launch from outside asked zalor to do once the window is up and signed in: a `zalo:`
/// or `https://zalo.me/...` link, files from "Open with", a desktop action.
#[derive(Clone, PartialEq, Eq)]
pub enum LaunchIntent {
    /// Start a new chat: the chat list with the search box focused ("New message" action).
    NewMessage,
    /// A `zalo.me/<phone>` link: look the number up (Message or Add friend).
    FindPhone(String),
    /// A `zalo.me/g/<id>` link (the full `https://zalo.me/g/<id>` form): the join-group dialog.
    JoinGroup(String),
    /// `zalo://creategroup`: the new-group dialog.
    CreateGroup,
    /// A shortcut on a phone's home screen ([`home_view::shortcut_link`]).
    Home(home_view::Action),
    /// Files to send: a "send to..." conversation picker, then the usual attach path.
    SendFiles(Vec<std::path::PathBuf>),
    /// A phone's call shortcut (`zalor://call/<chat>`): asked about before anything rings.
    CallChat(ConvId),
}

zalo_redact::redacted_debug!(
    enum LaunchIntent {
        NewMessage,
        FindPhone,
        JoinGroup,
        CreateGroup,
        Home,
        SendFiles,
        CallChat,
    }
);

/// What a `zalo:` or `zalo.me` link from outside asks for. The one way in for the desktop and
/// the phone; what it asks of Zalo is confirmed first (`app/link_ask.rs`).
#[must_use]
pub fn link_intent(text: &str) -> Option<LaunchIntent> {
    use zalor_model::links::{Link, parse_link};
    if let Some(chat) = text.strip_prefix("zalor://call/") {
        let id = chat.strip_prefix("u:")?;
        let plain = !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit());
        return plain.then(|| LaunchIntent::CallChat(ConvId::new(chat)));
    }
    Some(match parse_link(text)? {
        Link::Group(link) => LaunchIntent::JoinGroup(link),
        // The find page takes a username as it takes a number.
        Link::Phone(who) | Link::Username(who) => LaunchIntent::FindPhone(who),
        Link::CreateGroup => LaunchIntent::CreateGroup,
    })
}

/// Something the desktop side asks the window to do.
#[derive(Clone, PartialEq, Eq)]
pub enum ShellRequest {
    /// An xdg-activation token for the request that follows (second launch, notification
    /// click): Wayland moves focus to the window only when it presents one. Sent right before
    /// the request it belongs to, on the same channel; dropped if that request does not show
    /// the window.
    ActivationToken(String),
    /// Bring the window forward for a second launch (and, where the compositor will not move
    /// focus, ask for the user's attention). Same as `Show` otherwise.
    Raise,
    /// A message was just notified: mark the window as wanting attention (the X11 urgency hint,
    /// xdg-activation on Wayland) unless it has the focus. Never opens or raises it.
    Attention,
    /// Open the window and carry out a launch intent (queued until signed in).
    Launch(LaunchIntent),
    /// Open (or raise and focus) the window (tray "Show", a second launch).
    Show,
    /// Close the window to the tray.
    Hide,
    /// Tray icon click.
    ToggleVisible,
    /// Open the window and this conversation (notification click).
    OpenConversation(ConvId),
    /// Quit the app, even if close-to-tray is on.
    Quit,
    /// Pick up incoming call `call_id` and show the window (notification "Accept").
    AnswerCall { call_id: u32 },
    /// Decline incoming call `call_id` (notification "Decline").
    DeclineCall { call_id: u32 },
    /// Mark the conversation read without opening it or showing the window (notification
    /// "Mark as read").
    MarkRead(ConvId),
    /// Send `text` to the conversation without showing the window (notification inline reply).
    /// The conversation counts as read afterwards.
    Reply { conv: ConvId, text: String },
    /// The desktop's screen locked: engage the app lock if a passcode is set. Unlike the
    /// shortcut, it never opens the dialog to set one, and it does not show the window.
    LockApp,
    /// Mute or unmute our microphone in the running call, without showing the window (global
    /// shortcut).
    ToggleCallMute,
}

zalo_redact::redacted_debug!(
    enum ShellRequest {
        ActivationToken,
        Raise,
        Attention,
        Show,
        Hide,
        ToggleVisible,
        OpenConversation,
        Quit,
        AnswerCall,
        DeclineCall,
        MarkRead,
        Reply,
        LockApp,
        ToggleCallMute,
    },
    nested { Launch }
);

/// Whether `token` can be presented: not empty and one line, as the single-instance wire format
/// and the protocol need.
pub fn usable_token(token: &str) -> bool {
    !token.is_empty() && !token.chars().any(char::is_control)
}

/// Set while a quit request waits for the UI to take it; see [`ShellSender::with_quit_watchdog`].
static QUIT_PENDING: AtomicBool = AtomicBool::new(false);

/// The UI took the quit request: the watchdog stands down.
pub(crate) fn quit_acknowledged() {
    QUIT_PENDING.store(false, Ordering::SeqCst);
}

/// What [`apply_conversation_request`] did with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    /// Not one that only touches the model.
    Other,
    Done,
    /// Behind the app lock.
    Refused,
}

/// Applies the requests that only touch the model (notification "Mark as read" and the inline
/// reply) to `model`. Needs no window and no frame.
/// Behind the app lock (`locked`) they are refused, as Android refuses them: the button may be
/// on a notification shown before the lock.
pub(crate) fn apply_conversation_request(
    model: &SharedModel,
    request: &ShellRequest,
    locked: bool,
) -> Applied {
    // Muting the microphone needs no unlocking: it shows nothing and the call goes on anyway.
    // Unmuting does: whoever is at a locked computer must not open the microphone.
    if *request == ShellRequest::ToggleCallMute {
        let mut core = model.lock();
        let muted = core.state().call().map(|c| c.muted);
        if locked && muted == Some(true) {
            log::info!("zalor is locked; the microphone stays muted");
            return Applied::Refused;
        }
        let command = muted.and_then(|m| core.state_mut().set_call_muted(!m));
        core.dispatch_all(command);
        return Applied::Done;
    }
    if !matches!(
        request,
        ShellRequest::MarkRead(_) | ShellRequest::Reply { .. }
    ) {
        return Applied::Other;
    }
    if locked {
        log::info!("zalor is locked; ignoring a notification button");
        return Applied::Refused;
    }
    let mut core = model.lock();
    if core.state().switching_accounts() {
        log::info!("the account is being changed; ignoring a notification button");
        return Applied::Refused;
    }
    let commands = match request {
        ShellRequest::MarkRead(conv) => core.state_mut().mark_conversation_read(conv),
        ShellRequest::Reply { conv, text } => {
            let now = crate::time_fmt::now();
            let state = core.state_mut();
            let mut commands: Vec<_> = state.send_text(conv, text, now).into_iter().collect();
            commands.extend(state.mark_conversation_read(conv));
            commands
        }
        _ => return Applied::Other,
    };
    core.dispatch_all(commands);
    Applied::Done
}

/// The desktop side's handle for sending [`ShellRequest`]s. Wakes the UI after each send.
///
/// Requests that need no window are applied on the calling thread once a model is attached
/// ([`Self::attach_model`]); the rest queue for the UI's next root pass. That pass can be late: a
/// Wayland compositor withholds frame callbacks from a window on another workspace, and a
/// presenting thread then waits for one. [`Self::with_quit_watchdog`] makes Quit independent of it.
#[derive(Clone)]
pub struct ShellSender {
    tx: Sender<ShellRequest>,
    waker: Waker,
    model: Arc<OnceLock<SharedModel>>,
    quit_watchdog: Option<Duration>,
}

impl std::fmt::Debug for ShellSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellSender")
            .field("model_attached", &self.model.get().is_some())
            .field("quit_watchdog", &self.quit_watchdog)
            .finish_non_exhaustive()
    }
}

impl ShellSender {
    /// Lets [`ShellRequest::MarkRead`] and [`ShellRequest::Reply`] run on the sending thread
    /// instead of waiting for a UI frame. Only the first model counts.
    pub fn attach_model(&self, model: SharedModel) {
        let _ = self.model.set(model);
    }

    /// If the UI has not taken a [`ShellRequest::Quit`] within `after`, the process exits: the
    /// UI thread is stuck (a blocked present, a driver), and Quit must not depend on it.
    #[must_use]
    pub fn with_quit_watchdog(mut self, after: Duration) -> Self {
        self.quit_watchdog = Some(after);
        self
    }

    /// Sends `request` preceded by its activation token, when there is a usable one.
    pub fn send_activated(&self, token: Option<String>, request: ShellRequest) -> bool {
        if let Some(token) = token.filter(|t| usable_token(t)) {
            self.tx.send(ShellRequest::ActivationToken(token)).ok();
        }
        self.send(request)
    }

    /// Sends a notification's inline reply. Returns `false` when the app lock refused it: the
    /// caller then tells the user that it was not sent.
    #[must_use]
    pub fn reply(&self, conv: ConvId, text: String) -> bool {
        self.reply_locked(conv, text, crate::app_lock_ui::is_locked())
    }

    fn reply_locked(&self, conv: ConvId, text: String, locked: bool) -> bool {
        let request = ShellRequest::Reply { conv, text };
        let Some(model) = self.model.get() else {
            self.send(request);
            return true;
        };
        let applied = apply_conversation_request(model, &request, locked);
        self.waker.wake();
        applied != Applied::Refused
    }

    /// Returns `false` once the UI is gone.
    pub fn send(&self, request: ShellRequest) -> bool {
        if let Some(model) = self.model.get()
            && apply_conversation_request(model, &request, crate::app_lock_ui::is_locked())
                != Applied::Other
        {
            // The window shows the change on its next frame.
            self.waker.wake();
            return true;
        }
        if request == ShellRequest::Quit
            && let Some(after) = self.quit_watchdog
        {
            QUIT_PENDING.store(true, Ordering::SeqCst);
            let spawned = std::thread::Builder::new()
                .name("zalor-quit-watchdog".into())
                .spawn(move || {
                    std::thread::sleep(after);
                    if QUIT_PENDING.load(Ordering::SeqCst) {
                        log::warn!(
                            "the window did not take the quit request in {after:?}; exiting"
                        );
                        crate::diagnostics::crash::clean_exit();
                        std::process::exit(0);
                    }
                });
            if let Err(e) = spawned {
                log::warn!("cannot start the quit watchdog: {e}");
            }
        }
        let ok = self.tx.send(request).is_ok();
        self.waker.wake();
        ok
    }
}

/// Creates the desktop → UI request channel.
pub fn shell_channel(waker: &Waker) -> (ShellSender, Receiver<ShellRequest>) {
    let (tx, rx) = mpsc::channel();
    (
        ShellSender {
            tx,
            waker: waker.clone(),
            model: Arc::default(),
            quit_watchdog: None,
        },
        rx,
    )
}

/// What the window looks like to the desktop side. Reported whenever it changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent window and account flags"
)]
pub struct ShellStatus {
    pub signed_in: bool,
    /// [`State::total_unread`].
    pub unread: u32,
    /// The window exists, is shown and is not minimized.
    pub visible: bool,
    /// The window has keyboard focus.
    pub focused: bool,
    /// The open conversation.
    pub active: Option<ConvId>,
    /// The conversations with unread messages, sorted. The notifier closes the notifications of
    /// the ones that left this list (read here or on another device).
    pub unread_convs: std::sync::Arc<[ConvId]>,
    /// The conversations that count towards `unread` (muted ones only with a mention), most
    /// recent first, for the tray's menu. The window fills it in; empty from the model alone.
    pub top_unread: std::sync::Arc<[UnreadConv]>,
    /// The account is in busy mode: message notifications and their sound are off.
    pub busy: bool,
    /// The app lock is on: the tray lists no conversations.
    pub locked: bool,
}

/// One unread conversation in the tray's list.
#[derive(Clone, PartialEq, Eq)]
pub struct UnreadConv {
    pub conv: ConvId,
    pub name: String,
    pub count: u32,
}

zalo_redact::redacted_debug!(struct UnreadConv { conv, count });

/// The look the desktop asks for (xdg-desktop-portal on Linux). Fields the desktop does not
/// provide stay `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemAppearance {
    /// The colour scheme: `Some(true)` dark, `Some(false)` light, `None` no preference.
    pub dark: Option<bool>,
    /// The accent colour, sRGB.
    pub accent: Option<[u8; 3]>,
    /// The desktop asks for more contrast.
    pub high_contrast: Option<bool>,
    /// The desktop asks for less motion.
    pub reduced_motion: Option<bool>,
}

impl ShellStatus {
    /// The user is looking at the window.
    pub fn attended(&self) -> bool {
        self.visible && self.focused
    }

    /// The user is looking at `conv` right now: the window is shown and focused and `conv` is
    /// the open conversation.
    pub fn attending(&self, conv: &ConvId) -> bool {
        self.attended() && self.active.as_ref() == Some(conv)
    }
}

/// A new message from someone else, for a desktop notification.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one notice"
)]
pub struct MessageNotice {
    pub conv: ConvId,
    pub conv_name: String,
    pub group: bool,
    pub sender_name: String,
    /// Who wrote or reacted, for their picture.
    pub sender: Option<zalor_model::UserId>,
    /// One line of text ([`zalor_model::MessageBody::preview_text`]).
    pub preview: String,
    pub ts: Timestamp,
    /// A friend request, not a message: `preview` is its greeting.
    pub request: bool,
    /// The message mentions the account (`@me`) or everyone (`@All`) in a group.
    pub mention: bool,
    /// The mention is of everyone only, not of the account by name.
    pub everyone: bool,
    /// A due reminder, not a message.
    pub reminder: bool,
    /// The picture for the notification: the group's avatar, or the sender's in a 1-1 chat
    /// (a URL; the notifier looks it up in the local picture cache).
    pub avatar_url: Option<String>,
    /// The chat is hidden behind the PIN: the notice carries no names, text or picture, and the
    /// notification shows none and offers no reply.
    pub private: bool,
    pub kind: NoticeKind,
    /// The message told about, when the notice is one: recalled, deleted or disappeared, its
    /// notification goes ([`crate::NoticeSink::withdrawn`]).
    pub msg: Option<MsgId>,
    /// When that message disappears, in milliseconds.
    pub expires_ms: Option<i64>,
    /// The thumbnail of a photo the notification may show (a URL): none for a photo that
    /// disappears, of a chat where sharing is blocked, or of a hidden chat.
    pub picture: Option<String>,
}

zalo_redact::redacted_debug!(struct MessageNotice { conv, group, ts, request, mention, everyone, reminder, private });

/// What a [`MessageNotice`] is about. The `preview` of the last two is zalor's own wording, not
/// message content, so it is shown with previews off too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoticeKind {
    #[default]
    Message,
    /// A reaction to the account's message.
    Reaction,
    /// A friend's birthday is today.
    Birthday,
    /// A snooze the user set is over: a muted chat does not hold it back.
    Snooze,
    /// The daily summary of "Catch up" (`catch_up_notice`).
    CatchUp,
}

/// A call event for a desktop notification.
#[derive(Clone, PartialEq, Eq)]
pub enum CallNotice {
    /// Someone calls: ring, with accept and decline. For a group call (`group`), `conv` is the
    /// group and `peer_name` its name; the conversation's mute applies to it.
    Incoming {
        call_id: u32,
        conv: ConvId,
        peer_name: String,
        video: bool,
        group: bool,
    },
    /// The incoming call stopped ringing (answered, declined, missed). `text` says how.
    Over { call_id: u32, text: String },
}

zalo_redact::redacted_debug!(
    enum CallNotice {
        Incoming,
        Over,
    }
);

/// Implemented by the app crate. Every method runs on the UI thread and must not block.
pub trait DesktopHooks {
    /// Called once, on the first root pass, on the main thread with the event loop running.
    /// Tray libraries that need the main thread (tray-icon on macOS) start here.
    fn started(&mut self) {}

    /// The status changed since the last call. Also called while the window is closed.
    fn status_changed(&mut self, _status: &ShellStatus) {}

    /// The layout preferences (zoom, chat-list width) changed; store them for the next launch
    /// ([`crate::LaunchOptions::prefs`]). Not called while a splitter is being dragged.
    fn prefs_changed(&mut self, _prefs: &crate::UiPrefs) {}

    /// The native window's placement changed. Store it for the next launch
    /// ([`crate::LaunchOptions::window`]); writes are debounced by the app.
    fn window_state_changed(&mut self, _state: &crate::WindowState) {}

    /// The window painted its first frames (or startup succeeded without a window). The start
    /// guard uses it to know that the previous start really got somewhere.
    fn window_ready(&mut self) {}

    /// The stored app preferences (theme, language, notifications, start-up, mutes). Read when
    /// the window starts and again on every root pass, so a change made elsewhere (the tray
    /// menu) shows up in Settings. `None` keeps the window's own defaults.
    fn app_prefs(&mut self) -> Option<crate::AppPrefs> {
        None
    }

    /// The Settings dialog changed the app preferences; store and apply them.
    fn app_prefs_changed(&mut self, _prefs: &crate::AppPrefs) {}

    /// The desktop's colour scheme and accent. Read on every root pass (cheap: the
    /// app keeps the latest value and wakes the UI when it changes).
    fn system_appearance(&mut self) -> Option<SystemAppearance> {
        None
    }

    /// The user asked for a backup job (Settings, Sync & backup). Must not block: run it on a
    /// thread and report through [`Self::backup_status`].
    fn backup_request(&mut self, _request: crate::BackupRequest, _account: Option<String>) {}

    /// How the backup job is doing.
    fn backup_status(&mut self) -> crate::BackupStatus {
        crate::BackupStatus::default()
    }

    /// The user asked for a storage job (Settings, Data & storage). Must not block: run it on a
    /// thread and report through [`Self::storage_status`].
    fn storage_request(&mut self, _request: crate::StorageRequest) {}

    /// Account `uid` was removed from this device: delete what the app keeps for it (imported
    /// history, saved bank accounts, preferences). Must not block.
    fn forget_account(&mut self, _uid: &str) {}

    /// How the storage job and the last scan are doing.
    fn storage_status(&mut self) -> crate::StorageStatus {
        crate::StorageStatus::default()
    }

    /// Read `text` aloud with the system voice; `None` stops it.
    fn speak(&mut self, _text: Option<String>) {}

    /// Whether there is a system voice, and whether it is speaking.
    fn speech(&mut self) -> crate::Speech {
        crate::Speech::Unavailable
    }

    /// What the desktop app can do beyond the preferences (global shortcuts, the check for new
    /// versions) and how that is going. Read while Settings is open.
    fn desktop_info(&mut self) -> crate::desktop_prefs::DesktopInfo {
        crate::desktop_prefs::DesktopInfo::default()
    }

    /// "Check for updates" was pressed. Must not block.
    fn check_for_updates(&mut self) {}

    /// The user closed the window. Return `true` to close it to the tray (the process, tray,
    /// notifier and client keep running) instead of quitting.
    fn close_to_tray(&mut self) -> bool {
        false
    }

    /// Whether [`Self::on_this_day`] shows anything.
    fn notifies_on_this_day(&self) -> bool {
        false
    }

    /// Say that the gallery has photos from this day in earlier years. Only when the user
    /// switched it on; a count alone. Must not block. `false` when this is not the moment
    /// (do not disturb, busy mode, the night): it is asked again later.
    fn on_this_day(&mut self, _count: usize, _busy: bool) -> bool {
        false
    }

    /// The app is about to exit.
    fn exiting(&mut self) {}
}

/// What [`crate::launch`] needs for desktop integration.
pub struct Desktop {
    pub hooks: Box<dyn DesktopHooks>,
    pub requests: Receiver<ShellRequest>,
}

/// The parts of a [`zalor_model::ClientEvent::MessageReceived`] needed for a notice, taken
/// before the event is applied, if it is a new message from someone else.
pub(crate) struct PendingNotice {
    conv: ConvId,
    msg: MsgId,
    sender: UserId,
    preview: String,
    ts: Timestamp,
    mention: bool,
    everyone: bool,
}

/// What a notification says of a place: that one was sent, never where (it shows on a locked
/// phone).
fn place_preview(body: &zalor_model::MessageBody) -> Option<String> {
    let zalor_model::MessageBody::Location(l) = body else {
        return None;
    };
    let key = if l.live.is_some() {
        "notify.live_location"
    } else {
        "notify.location"
    };
    Some(crate::i18n::t(key).to_owned())
}

impl PendingNotice {
    /// Checks against the state **before** applying: not our own message, not a duplicate, not
    /// the echo of an optimistic send.
    pub(crate) fn check(state: &State, conv: &ConvId, message: &IncomingMessage) -> Option<Self> {
        let me = state.account().map(|a| &a.user_id);
        if me.is_none_or(|me| me == &message.sender) {
            return None;
        }
        if state.is_old_news(conv, &message.server_id, message.ts) {
            return None;
        }
        if let Some(window) = state.messages(conv)
            && (window.by_server_id(&message.server_id).is_some()
                || message
                    .local_id
                    .is_some_and(|id| window.by_local_id(id).is_some()))
        {
            return None;
        }
        // An update of a live location is no message, so nobody is told.
        if let zalor_model::MessageBody::Location(l) = &message.body
            && l.update_of().is_some()
        {
            return None;
        }
        let mut preview = task_preview(state, &message.sender, &message.body)
            .or_else(|| place_preview(&message.body))
            .unwrap_or_else(|| crate::system_line::body_line(&message.body));
        if state.not_encrypted(Some(&message.server_id), &message.body) {
            preview = format!("{}: {preview}", crate::i18n::t("e2ee.plain_mark"));
        }
        Some(Self {
            conv: conv.clone(),
            msg: message.server_id.clone(),
            sender: message.sender.clone(),
            preview,
            ts: message.ts,
            mention: me.is_some_and(|me| mentions_me(me, &message.body)),
            everyone: me.is_some_and(|me| !mentions_by_name(me, &message.body)),
        })
    }

    /// Builds the notice from the state **after** applying, which knows the conversation even if
    /// the message created it.
    pub(crate) fn finish(self, state: &State) -> MessageNotice {
        let conversation = state.conversation(&self.conv);
        let sender_name = state.display_name(&self.sender).to_owned();
        let group = conversation.is_some_and(zalor_model::Conversation::is_group);
        let avatar_url = if group {
            conversation.and_then(|c| c.avatar_url.clone())
        } else {
            conversation.and_then(|c| c.avatar_url.clone()).or_else(|| {
                state
                    .profile(&self.sender)
                    .and_then(|p| p.avatar_url.clone())
            })
        }
        .filter(|u| !u.is_empty());
        let expires_ms = state
            .messages(&self.conv)
            .and_then(|window| window.by_server_id(&self.msg))
            .and_then(|m| {
                let ttl = state.message_ttl(m);
                (ttl > 0).then(|| m.ts.millis().saturating_add(ttl))
            });
        let picture = expires_ms
            .is_none()
            .then(|| notice_picture(state, &self.conv, &self.msg))
            .flatten();
        let notice = MessageNotice {
            picture,
            msg: Some(self.msg.clone()),
            expires_ms,
            conv_name: conversation.map_or_else(|| sender_name.clone(), |c| c.name.clone()),
            group,
            sender_name,
            sender: Some(self.sender),
            preview: self.preview,
            ts: self.ts,
            conv: self.conv,
            request: false,
            mention: self.mention && group,
            everyone: self.mention && self.everyone && group,
            reminder: false,
            avatar_url,
            kind: NoticeKind::Message,
            private: false,
        };
        notice.redacted_if_hidden(state)
    }
}

impl CallNotice {
    /// The notice as the system may draw it ([`zalor_model::storage::system_text`]).
    pub(crate) fn tidied(mut self) -> Self {
        if let Self::Incoming { peer_name, .. } = &mut self {
            *peer_name = zalor_model::storage::system_text(peer_name);
        }
        self
    }
}

impl MessageNotice {
    /// The notice as the system may draw it ([`zalor_model::storage::system_text`]).
    pub(crate) fn tidied(mut self) -> Self {
        for text in [
            &mut self.conv_name,
            &mut self.sender_name,
            &mut self.preview,
        ] {
            *text = zalor_model::storage::system_text(text);
        }
        self
    }

    /// Empties everything that tells who wrote what if the chat is hidden.
    pub(crate) fn redacted_if_hidden(mut self, state: &State) -> Self {
        if state.is_hidden(&self.conv) {
            self.conv_name = String::new();
            self.sender_name = String::new();
            self.preview = String::new();
            self.avatar_url = None;
            self.picture = None;
            self.private = true;
        }
        self
    }
}

/// The thumbnail of the photo `msg`, when a notification may show it: only a thumbnail (the
/// photo itself may be large), and not where copying it is not wanted.
fn notice_picture(state: &State, conv: &ConvId, msg: &MsgId) -> Option<String> {
    use zalor_model::{AttachmentKind, MessageBody};
    if state.is_hidden(conv) || state.sharing_blocked(conv) {
        return None;
    }
    let message = state.messages(conv)?.by_server_id(msg)?;
    let MessageBody::Attachment(photo) = &message.body else {
        return None;
    };
    matches!(
        photo.kind,
        AttachmentKind::Image { .. } | AttachmentKind::Gif { .. }
    )
    .then(|| photo.thumb_url.clone())
    .flatten()
    .filter(|url| !url.is_empty())
}

/// What a `chat.todo` line says in a notification: who did what to which task. `state` is from
/// before the line, so the board still holds the task's old statuses.
fn task_preview(state: &State, sender: &UserId, body: &zalor_model::MessageBody) -> Option<String> {
    use zalor_model::LineKind;
    let zalor_model::MessageBody::Task(card) = body else {
        return None;
    };
    let key = match zalor_model::line_kind(card, sender, state.todo().task(&card.task.id)) {
        LineKind::Assigned => "todo.notify.assigned",
        LineKind::AskedUpdate => "todo.notify.ding",
        LineKind::Due => "todo.notify.due",
        LineKind::Repeat => "todo.notify.repeat",
        LineKind::Accepted => "todo.notify.accepted",
        LineKind::Completed => "todo.notify.done",
        LineKind::Reopened => "todo.notify.reopened",
        LineKind::Deleted => "todo.notify.deleted",
        LineKind::Updated => "todo.notify.updated",
    };
    let text = crate::i18n::tf(key, &[("name", state.display_name(sender))]);
    Some(format!("{text}: {}", card.task.content))
}

/// Whether `body` mentions `me` by name (`@All` does not count).
fn mentions_by_name(me: &UserId, body: &zalor_model::MessageBody) -> bool {
    matches!(body, zalor_model::MessageBody::RichText(rich)
        if rich.mentions.iter().any(|m| m.kind != zalor_model::MentionKind::All && m.uid == me.as_str()))
}

/// Whether `body` mentions `me` or everyone.
fn mentions_me(me: &UserId, body: &zalor_model::MessageBody) -> bool {
    let zalor_model::MessageBody::RichText(rich) = body else {
        return false;
    };
    rich.mentions
        .iter()
        .any(|m| m.kind == zalor_model::MentionKind::All || m.uid == me.as_str())
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_must_be_one_clean_line() {
        assert!(super::usable_token("abc_123-XYZ"));
        assert!(!super::usable_token(""));
        assert!(!super::usable_token("a\nb"));
    }

    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, MessageBody, MsgId, Profile,
    };

    use super::*;

    /// A reply refused behind the app lock is reported to the caller, so the user can be told.
    #[test]
    fn a_reply_refused_by_the_lock_is_reported() {
        let (commands, sent) = mpsc::channel();
        let model = SharedModel::new(Box::new(commands), &crate::ModelOptions::default());
        {
            let mut core = model.lock();
            for event in [
                ClientEvent::LoggedIn(Account {
                    user_id: UserId::new("me"),
                    display_name: "Tôi".into(),
                    phone: None,
                    avatar_url: None,
                }),
                ClientEvent::ConversationsLoaded(vec![Conversation::new(
                    ConvId::new("g"),
                    ConversationKind::Group { member_count: 3 },
                    "g",
                )]),
            ] {
                core.apply(event);
            }
        }
        let (shell, _requests) = shell_channel(&Waker::new());
        shell.attach_model(model);
        sent.try_iter().for_each(drop);
        assert!(!shell.reply_locked(ConvId::new("g"), "ok".into(), true));
        assert_eq!(sent.try_iter().count(), 0, "nothing is sent");
        assert!(shell.reply_locked(ConvId::new("g"), "ok".into(), false));
        assert!(sent.try_iter().count() > 0);
    }

    fn state() -> State {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        state.apply(ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("lan"),
            display_name: "Lan".into(),
            avatar_url: None,
        }]));
        state.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            ConvId::new("g"),
            ConversationKind::Group { member_count: 3 },
            "Nhóm Gia Đình",
        )]));
        state
    }

    fn incoming(id: &str, sender: &str) -> IncomingMessage {
        IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(1_700_000_000_000),
            body: MessageBody::Text("Ăn cơm chưa?\nline two".into()),
            reactions: zalor_model::Reactions::default(),
        }
    }

    #[test]
    fn notices_only_new_messages_from_others() {
        let mut state = state();
        let conv = ConvId::new("g");
        let message = incoming("m1", "lan");
        let pending = PendingNotice::check(&state, &conv, &message).expect("new incoming");
        state.apply(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: message.clone(),
        });
        let notice = pending.finish(&state);
        assert_eq!(notice.conv_name, "Nhóm Gia Đình");
        assert_eq!(notice.sender_name, "Lan");
        assert_eq!(notice.preview, "Ăn cơm chưa?");
        assert!(notice.group);

        // The same server id again is a duplicate.
        assert!(PendingNotice::check(&state, &conv, &message).is_none());
        // Our own messages (sent from another device) are not notified.
        assert!(PendingNotice::check(&state, &conv, &incoming("m2", "me")).is_none());
    }

    #[test]
    fn only_a_lasting_photo_has_a_picture() {
        use zalor_model::{Attachment, AttachmentKind};
        let photo = |id: &str, kind| {
            let mut message = incoming(id, "lan");
            message.body = MessageBody::Attachment(Attachment {
                kind,
                url: Some("https://p.zdn.vn/full.jpg".into()),
                thumb_url: Some("https://p.zdn.vn/thumb.jpg".into()),
                ..Attachment::default()
            });
            message
        };
        let mut state = state();
        let conv = ConvId::new("g");
        let image = AttachmentKind::Image {
            width: 1,
            height: 1,
        };
        for (message, expected) in [
            (photo("m1", image), Some("https://p.zdn.vn/thumb.jpg")),
            (photo("m2", AttachmentKind::File), None),
        ] {
            let pending = PendingNotice::check(&state, &conv, &message).unwrap();
            state.apply(ClientEvent::MessageReceived {
                conv: conv.clone(),
                message,
            });
            assert_eq!(pending.finish(&state).picture.as_deref(), expected);
        }
    }

    #[test]
    fn a_hidden_chat_notice_tells_nothing() {
        let mut state = state();
        let conv = ConvId::new("g");
        state.apply(zalor_model::ClientEvent::List(
            zalor_model::ListEvent::HiddenSet(vec![conv.clone()]),
        ));
        let message = incoming("m1", "lan");
        let pending = PendingNotice::check(&state, &conv, &message).expect("new incoming");
        state.apply(zalor_model::ClientEvent::MessageReceived {
            conv: conv.clone(),
            message,
        });
        let notice = pending.finish(&state);
        assert!(notice.private);
        assert_eq!(notice.conv, conv);
        assert_eq!(
            (notice.conv_name, notice.sender_name, notice.preview),
            (String::new(), String::new(), String::new())
        );
        assert_eq!(notice.avatar_url, None);
    }

    #[test]
    fn a_mention_of_me_or_everyone_marks_the_notice() {
        use zalor_model::{Mention, MentionKind, RichText};
        let mentioned = |id: &str, uid: &str, kind| {
            let mut rich = RichText::plain("@x hi");
            rich.mentions.push(Mention {
                uid: uid.into(),
                pos: 0,
                len: 2,
                kind,
            });
            let mut message = incoming(id, "lan");
            message.body = MessageBody::RichText(rich);
            message
        };
        let mut state = state();
        let conv = ConvId::new("g");
        for (message, expected) in [
            (mentioned("m1", "me", MentionKind::User), true),
            (mentioned("m2", Mention::ALL_UID, MentionKind::All), true),
            (mentioned("m3", "someone", MentionKind::User), false),
            (incoming("m4", "lan"), false),
        ] {
            let pending = PendingNotice::check(&state, &conv, &message).unwrap();
            state.apply(ClientEvent::MessageReceived {
                conv: conv.clone(),
                message,
            });
            assert_eq!(pending.finish(&state).mention, expected);
        }
    }

    #[test]
    fn the_notice_carries_the_group_or_sender_avatar() {
        let mut state = state();
        state.apply(ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("lan"),
            display_name: "Lan".into(),
            avatar_url: Some("https://x/lan.jpg".into()),
        }]));
        let mut group = Conversation::new(
            ConvId::new("g2"),
            ConversationKind::Group { member_count: 3 },
            "Nhóm 2",
        );
        group.avatar_url = Some("https://x/group.jpg".into());
        state.apply(ClientEvent::ConversationsLoaded(vec![
            group,
            Conversation::new(
                ConvId::new("g"),
                ConversationKind::Group { member_count: 3 },
                "Nhóm Gia Đình",
            ),
            Conversation::new(
                ConvId::new("d"),
                ConversationKind::Direct {
                    peer: UserId::new("lan"),
                },
                "Lan",
            ),
        ]));
        let notice = |conv: &str, id: &str, state: &mut State| {
            let conv = ConvId::new(conv);
            let message = incoming(id, "lan");
            let pending = PendingNotice::check(state, &conv, &message).unwrap();
            state.apply(ClientEvent::MessageReceived { conv, message });
            pending.finish(state)
        };
        assert_eq!(
            notice("g2", "m1", &mut state).avatar_url.as_deref(),
            Some("https://x/group.jpg")
        );
        assert_eq!(
            notice("d", "m2", &mut state).avatar_url.as_deref(),
            Some("https://x/lan.jpg")
        );
        // A group without a picture shows none (the app icon stays).
        assert_eq!(notice("g", "m3", &mut state).avatar_url, None);
    }

    #[test]
    fn echo_of_own_send_is_not_noticed() {
        let mut state = state();
        let conv = ConvId::new("g");
        let Some(zalor_model::Command::SendText { local_id, .. }) =
            state.send_text(&conv, "hi", Timestamp(1_700_000_000_000))
        else {
            panic!("send_text");
        };
        let mut echo = incoming("m9", "other-device");
        echo.local_id = Some(local_id);
        assert!(PendingNotice::check(&state, &conv, &echo).is_none());
    }

    #[test]
    fn unknown_conversation_falls_back_to_sender_name() {
        let mut state = state();
        let conv = ConvId::new("new-direct");
        let message = incoming("m1", "lan");
        let pending = PendingNotice::check(&state, &conv, &message).expect("new incoming");
        state.apply(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message,
        });
        let notice = pending.finish(&state);
        assert_eq!((notice.conv_name.as_str(), notice.group), ("Lan", false));
    }

    #[test]
    fn signed_out_messages_are_not_noticed() {
        let state = State::new();
        assert!(PendingNotice::check(&state, &ConvId::new("g"), &incoming("m1", "lan")).is_none());
    }
}

#[cfg(test)]
mod call_link_tests {
    use super::*;

    #[test]
    fn a_call_link_names_a_persons_chat_and_nothing_else() {
        let call = |text: &str| link_intent(text);
        assert_eq!(
            call("zalor://call/u:42"),
            Some(LaunchIntent::CallChat(ConvId::new("u:42")))
        );
        for bad in [
            "zalor://call/",
            "zalor://call/g:4",
            "zalor://call/u:4/x",
            "zalor://call/u:",
        ] {
            assert_eq!(call(bad), None, "{bad}");
        }
    }
}
