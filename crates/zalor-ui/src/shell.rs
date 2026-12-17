//! Hooks for desktop integration: tray, notifications, single instance and close-to-tray.
//!
//! The app crate implements [`DesktopHooks`] and talks back through a [`ShellSender`]. Neither
//! side exposes egui types, so the app crate does not depend on egui. The hooks run on the UI
//! (main) thread from [`eframe::App::logic`] of the root viewport, which runs whether or not the
//! window exists (see [`crate::launch`]). New-message notices do not go through the hooks: the
//! model thread hands them to a [`crate::NoticeSink`], so they never wait for a frame.

use std::sync::mpsc::{self, Receiver, Sender};

use zalor_model::{ConvId, IncomingMessage, State, Timestamp, UserId};

use crate::wiring::Waker;

/// What a launch from outside asked zalor to do once the window is up and signed in: a `zalo:`
/// or `https://zalo.me/...` link, files from "Open with", a desktop action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchIntent {
    /// Start a new chat: the chat list with the search box focused ("New message" action).
    NewMessage,
    /// A `zalo.me/<phone>` link: look the number up (Message or Add friend).
    FindPhone(String),
    /// A `zalo.me/g/<id>` link (the full `https://zalo.me/g/<id>` form): the join-group dialog.
    JoinGroup(String),
    /// `zalo://creategroup`: the new-group dialog.
    CreateGroup,
    /// Files to send: a "send to..." conversation picker, then the usual attach path.
    SendFiles(Vec<std::path::PathBuf>),
}

/// Something the desktop side asks the window to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellRequest {
    /// An xdg-activation token for the request that follows (second launch, notification
    /// click): Wayland moves focus to the window only when it presents one. Sent right before
    /// the request it belongs to, on the same channel; dropped if that request does not show
    /// the window.
    ActivationToken(String),
    /// Bring the window forward for a second launch (and, where the compositor will not move
    /// focus, ask for the user's attention). Same as `Show` otherwise.
    Raise,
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
}

/// Whether `token` can be presented: not empty and one line, as the single-instance wire format
/// and the protocol need.
pub fn usable_token(token: &str) -> bool {
    !token.is_empty() && !token.chars().any(char::is_control)
}

/// The desktop side's handle for sending [`ShellRequest`]s. Wakes the UI after each send.
#[derive(Clone, Debug)]
pub struct ShellSender {
    tx: Sender<ShellRequest>,
    waker: Waker,
}

impl ShellSender {
    /// Sends `request` preceded by its activation token, when there is a usable one.
    pub fn send_activated(&self, token: Option<String>, request: ShellRequest) -> bool {
        if let Some(token) = token.filter(|t| usable_token(t)) {
            self.tx.send(ShellRequest::ActivationToken(token)).ok();
        }
        self.send(request)
    }

    /// Returns `false` once the UI is gone.
    pub fn send(&self, request: ShellRequest) -> bool {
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
        },
        rx,
    )
}

/// What the window looks like to the desktop side. Reported whenever it changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
}

/// One unread conversation in the tray's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadConv {
    pub conv: ConvId,
    pub name: String,
    pub count: u32,
}

/// The look the desktop asks for (xdg-desktop-portal on Linux). Fields the desktop does not
/// provide stay `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemAppearance {
    /// The colour scheme: `Some(true)` dark, `Some(false)` light, `None` no preference.
    pub dark: Option<bool>,
    /// The accent colour, sRGB.
    pub accent: Option<[u8; 3]>,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageNotice {
    pub conv: ConvId,
    pub conv_name: String,
    pub group: bool,
    pub sender_name: String,
    /// One line of text ([`zalor_model::MessageBody::preview_text`]).
    pub preview: String,
    pub ts: Timestamp,
    /// A friend request, not a message: `preview` is its greeting.
    pub request: bool,
    /// The message mentions the account (`@me`) or everyone (`@All`) in a group.
    pub mention: bool,
    /// The picture for the notification: the group's avatar, or the sender's in a 1-1 chat
    /// (a URL; the notifier looks it up in the local picture cache).
    pub avatar_url: Option<String>,
}

/// A call event for a desktop notification.
#[derive(Clone, Debug, PartialEq, Eq)]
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
    fn backup_request(&mut self, _request: crate::BackupRequest) {}

    /// How the backup job is doing.
    fn backup_status(&mut self) -> crate::BackupStatus {
        crate::BackupStatus::default()
    }

    /// The user closed the window. Return `true` to close it to the tray (the process, tray,
    /// notifier and client keep running) instead of quitting.
    fn close_to_tray(&mut self) -> bool {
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
    sender: UserId,
    preview: String,
    ts: Timestamp,
    mention: bool,
}

impl PendingNotice {
    /// Checks against the state **before** applying: not our own message, not a duplicate, not
    /// the echo of an optimistic send.
    pub(crate) fn check(state: &State, conv: &ConvId, message: &IncomingMessage) -> Option<Self> {
        let me = state.account().map(|a| &a.user_id);
        if me.is_none_or(|me| me == &message.sender) {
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
        Some(Self {
            conv: conv.clone(),
            sender: message.sender.clone(),
            preview: crate::call_text::localize(&message.body.preview_text()),
            ts: message.ts,
            mention: me.is_some_and(|me| mentions_me(me, &message.body)),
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
        MessageNotice {
            conv_name: conversation.map_or_else(|| sender_name.clone(), |c| c.name.clone()),
            group,
            sender_name,
            preview: self.preview,
            ts: self.ts,
            conv: self.conv,
            request: false,
            mention: self.mention && group,
            avatar_url,
        }
    }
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
