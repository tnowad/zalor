//! The shared model and the thread that applies client events to it.
//!
//! Event application does not depend on frames or on a window existing: [`ModelThread`] blocks on
//! the client's event channel, applies what arrives to the [`State`] inside a [`SharedModel`],
//! dispatches follow-up commands, hands new-message notices to a [`NoticeSink`] and then wakes the
//! UI. The UI locks the same model to draw it and to run intents. So unread counts, the tray badge
//! and notifications stay current while the window is closed to the tray.
//!
//! Lock order: the UI thread may call egui while holding the model lock; the model thread never
//! holds the lock while it wakes the UI or calls the [`NoticeSink`].

use crate::i18n::{t, tf};
use crate::time_fmt::{Duration, Instant};
use std::panic::AssertUnwindSafe;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use zalor_model::{ClientEvent, Command, ConvId, MsgId, State, SurfaceId, VideoFeed};

use crate::shell::{CallNotice, MessageNotice, NoticeKind, PendingNotice, ShellStatus};
use crate::wiring::{CommandSink, Waker};

/// The longest one batch holds the model lock applying queued events (the first event of a batch
/// always applies, however long it takes).
const MAX_BATCH_TIME: Duration = Duration::from_millis(4);

#[derive(Clone, Debug)]
pub struct ModelOptions {
    /// At most this many client events are applied under one lock, so a large sync does not
    /// stall a frame waiting for the model. The rest follow right after.
    pub max_events_per_batch: usize,
    /// Request a QR code as soon as the app starts signed out.
    pub auto_start_login: bool,
    /// The pictures of a video call; the app's media side publishes into the same feed.
    pub video: VideoFeed,
}

impl Default for ModelOptions {
    fn default() -> Self {
        Self {
            max_events_per_batch: 256,
            auto_start_login: true,
            video: VideoFeed::new(),
        }
    }
}

/// Result of one batch of event application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pump {
    pub applied: usize,
    /// The batch cap was hit; more events may be waiting.
    pub more_pending: bool,
    /// The client side dropped its sender.
    pub disconnected: bool,
}

/// Where new-message notices go (the app's notifier). Called on the model thread, without the
/// model lock held; must not block.
pub trait NoticeSink: Send {
    /// A realtime message from someone else arrived. `status` is the window state at the time.
    fn message_arrived(&mut self, notice: MessageNotice, status: &ShellStatus);

    /// Messages that were recalled, deleted or disappeared: what was shown of them goes. Called
    /// after the notices of the same batch.
    fn withdrawn(&mut self, _gone: &[(ConvId, MsgId)]) {}

    /// A call rings, or stopped ringing.
    fn call(&mut self, _notice: CallNotice, _status: &ShellStatus) {}

    /// The call's tone changed (`None`: silence).
    fn call_tone(&mut self, _tone: Option<CallTone>) {}

    /// A batch of events has been applied: `status` is the state after it. Runs whether or not
    /// a window draws.
    fn batch_applied(&mut self, _status: &ShellStatus) {}

    /// How many queued messages need the user after a batch: failed, unconfirmed or held. A
    /// count alone: nothing of the messages or their chats.
    fn unsent(&mut self, _count: usize, _status: &ShellStatus) {}

    /// Another account is taking over: what was shown for the one before is withdrawn, as its
    /// conversation ids can name the next one's chats.
    fn account_changed(&mut self) {}
}

/// What should be heard about the call: a ringtone while one rings us, a ringback tone while
/// ours rings the other side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallTone {
    Ringtone {
        conv: zalor_model::ConvId,
        group: bool,
    },
    Ringback,
}

impl CallTone {
    /// The tone the model's call asks for.
    pub fn of(state: &State) -> Option<Self> {
        let call = state.call()?;
        match call.phase {
            zalor_model::CallPhase::Incoming => Some(Self::Ringtone {
                conv: call.conv.clone(),
                group: call.group.is_some(),
            }),
            zalor_model::CallPhase::Ringing if call.outgoing => Some(Self::Ringback),
            _ => None,
        }
    }
}

/// The model plus what the model and UI threads share around it.
#[expect(clippy::struct_excessive_bools, reason = "independent window flags")]
pub struct ModelCore {
    /// The muted chats, for the daily summary. Set by the UI.
    pub(crate) mutes: crate::mute::MuteList,
    pub(super) mute_exceptions: crate::mute::ExceptionList,
    /// The day whose birthdays were announced.
    /// When chats nobody opened were last let go of their old messages, in ms.
    trimmed_at: Option<i64>,
    accounts: crate::app::account_watch::AccountWatch,
    /// The account signed in at the last look, and whether one left that nobody has cleaned
    /// up after yet ([`Self::take_departed`]).
    signed_in_as: Option<zalor_model::UserId>,
    departed: bool,
    /// Who writes in which chat's message box ([`crate::app::composers`]).
    pub(super) composers: super::composers::Composers,
    birthdays_noticed: Option<zalor_model::contacts::Date>,
    birthdays_ahead_noticed: Option<zalor_model::contacts::Date>,
    /// Tells the reminder thread when to look next; `None` where there is none.
    reminders: Option<Sender<Option<zalor_model::Timestamp>>>,
    /// What it was told last.
    scheduled: Option<zalor_model::Timestamp>,
    /// Reminders wait while these last.
    quiet: crate::app_prefs::DoNotDisturb,
    hold: Option<Box<dyn Fn(i64) -> bool + Send>>,
    alarms: reminding::Alarms,
    state: State,
    commands: Box<dyn CommandSink>,
    max_events_per_batch: usize,
    client_gone: bool,
    /// What a chat on a surface asked of the main window.
    pub(crate) wishes: crate::host::handoff::Wishes,
    /// The window exists, is shown and is not minimized. Set by the UI.
    visible: bool,
    /// The window has keyboard focus. Set by the UI.
    focused: bool,
    /// The platform said the app is in the background ([`Self::set_background`]).
    background: bool,
    /// It went there since the UI last asked: a frame may only be drawn once it is back.
    went_to_background: bool,
    /// The open chat's messages are on the screen: no lock, page or viewer over them
    /// ([`Self::set_in_view`]).
    in_view: bool,
    /// Call notices from applied events, for the model thread to hand out.
    call_notices: Vec<CallNotice>,
    video: VideoFeed,
    /// The chats looked at beside the main window, the newest report last.
    watched: Vec<(SurfaceId, zalor_model::ConvId)>,
    /// Messages announced so far, and the chat of the newest.
    arrivals: (u64, Option<zalor_model::ConvId>),
    /// Events applied so far, part of [`Self::revision`].
    applied: u64,
    /// The unread figures of the status, for the revision they were counted at.
    unread_cache: std::cell::RefCell<Option<UnreadCache>>,
    /// An applied event changed accounts since the model thread last looked.
    account_changed: bool,
}

/// The revision the unread total and conversations were counted at, and both.
type UnreadCache = ((u64, u64), u32, Arc<[zalor_model::ConvId]>);

impl ModelCore {
    /// The pictures of the running video call.
    pub fn video(&self) -> &VideoFeed {
        &self.video
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// For intents; dispatch what they return with [`Self::dispatch_all`].
    pub fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    /// The client side has gone away (its channel closed).
    pub fn client_gone(&self) -> bool {
        self.client_gone
    }

    pub fn dispatch(&mut self, command: Command) {
        // What was stopped is on disk before anything else is asked.
        if let Some(save) = self.state.writing_flush() {
            self.send_command(save);
        }
        self.send_command(command);
    }

    fn send_command(&mut self, command: Command) {
        log::debug!("command: {command:?}");
        if !self.commands.send(command) {
            self.client_gone = true;
        }
    }

    pub fn dispatch_all(&mut self, commands: impl IntoIterator<Item = Command>) {
        for command in commands {
            self.dispatch(command);
        }
    }

    /// Moves whenever an event was applied or an intent changed what is kept of the model:
    /// while it stands, the chats, their unread counts and their names are as they were.
    pub(crate) fn revision(&self) -> (u64, u64) {
        (self.applied, self.state.changes())
    }

    /// The unread total and the unread conversations, counted again only after a change.
    fn unread(&self) -> (u32, Arc<[zalor_model::ConvId]>) {
        let key = self.revision();
        let mut cache = self.unread_cache.borrow_mut();
        match &*cache {
            Some((at, total, convs)) if *at == key => (*total, convs.clone()),
            _ => {
                let total = self.state.total_unread();
                let convs = self.state.unread_conversations();
                *cache = Some((key, total, convs.clone()));
                (total, convs)
            }
        }
    }

    /// What the desktop side (tray, notifier) sees.
    pub fn status(&self) -> ShellStatus {
        let (unread, unread_convs) = self.unread();
        // A conversation's own window or surface in front is where the user is.
        let watched = self.watched.last().map(|(_, conv)| conv.clone());
        ShellStatus {
            signed_in: self.state.account().is_some(),
            unread,
            visible: self.visible || watched.is_some(),
            focused: self.focused || watched.is_some(),
            active: watched.or_else(|| self.state.active().cloned()),
            unread_convs,
            top_unread: std::sync::Arc::from([]),
            busy: self.state.user_mode().is_busy(),
            locked: crate::app_lock_ui::is_locked(),
        }
    }

    /// The UI reports which pop-out window of the main window has the keyboard: what arrives
    /// there is read.
    pub fn set_watched(&mut self, conv: Option<zalor_model::ConvId>) {
        self.set_watched_by(SurfaceId::POPOUTS, conv);
    }

    /// [`Self::set_watched`] for one window or surface, whatever the others look at.
    pub fn set_watched_by(&mut self, by: SurfaceId, conv: Option<zalor_model::ConvId>) {
        // Behind the lock nothing is being read, whoever says otherwise.
        let conv = conv.filter(|_| !crate::app_lock_ui::is_locked());
        let held = self.watched.iter().find(|(s, _)| *s == by).map(|(_, c)| c);
        if held == conv.as_ref() {
            return;
        }
        self.watched.retain(|(s, _)| *s != by);
        self.watched.extend(conv.clone().map(|c| (by, c)));
        let commands = self.state.set_watched(by, conv);
        self.dispatch_all(commands);
    }

    /// A surface is gone: nothing is looked at or shown there.
    pub fn forget_surface(&mut self, by: SurfaceId) {
        self.set_watched_by(by, None);
        self.state.set_shown_apart(by, Vec::new());
    }

    /// The UI reports the window: whether it is shown and whether it has focus. Only while both
    /// hold does the open conversation count as read ([`State::set_attended`]).
    pub fn set_presence(&mut self, visible: bool, focused: bool) {
        let visible = visible && !self.background;
        self.visible = visible;
        self.focused = visible && focused;
        self.attend();
    }

    /// The UI reports, after drawing, whether the open chat could be seen.
    pub(crate) fn set_in_view(&mut self, in_view: bool) {
        self.in_view = in_view;
        self.attend();
    }

    /// The one place that says whether the open chat is being read: the window is shown, has the
    /// focus, is not locked, and nothing covers the chat.
    fn attend(&mut self) {
        let locked = crate::app_lock_ui::is_locked();
        let attended = self.visible && self.focused && self.in_view && !locked;
        if attended != self.state.is_attended() {
            let commands = self.state.set_attended(attended);
            self.dispatch_all(commands);
        }
    }

    /// The lock can fall due with no frame drawn: nothing that arrives from then on is read.
    fn attend_to_the_lock(&mut self) {
        if crate::app_lock_ui::is_locked() {
            for (by, _) in std::mem::take(&mut self.watched) {
                let commands = self.state.set_watched(by, None);
                self.dispatch_all(commands);
            }
            if self.state.is_attended() {
                let commands = self.state.set_attended(false);
                self.dispatch_all(commands);
            }
        }
    }

    /// For a platform whose window cannot be trusted to report that it left the screen
    /// (Android stops drawing instead): while set, nobody is reading, whatever the last frame
    /// said, so no read receipt goes out and messages in the open chat notify.
    pub(crate) fn take_went_to_background(&mut self) -> bool {
        std::mem::take(&mut self.went_to_background)
    }

    pub fn set_background(&mut self, background: bool) {
        self.background = background;
        if background {
            self.went_to_background = true;
            // Only the main window left: a surface says for itself when it does.
            self.set_watched(None);
            self.set_presence(false, false);
        }
        // No wake-ups for reminders while in the background.
        self.reschedule();
    }

    /// Applies one event and dispatches its follow-ups. Returns a notice (with the status at the
    /// time) for a new message from someone else.
    pub fn apply(&mut self, event: ClientEvent) -> Option<(MessageNotice, ShellStatus)> {
        let notice = self.apply_event(event);
        self.state.stamp_reaction_bursts(crate::time_fmt::now());
        self.look_at_account();
        notice.map(|notice| (notice, self.status()))
    }

    /// A signal for every sign-in and sign-out from now on.
    pub fn account_changes(&mut self) -> Receiver<()> {
        self.accounts.add()
    }

    fn look_at_account(&mut self) {
        let account = self.state.account().map(|a| a.user_id.as_str());
        self.accounts.look(account);
        self.note_departure();
    }

    fn note_departure(&mut self) {
        let now = match self.state.session() {
            zalor_model::Session::SignedIn(account) => Some(&account.user_id),
            _ => None,
        };
        if self.signed_in_as.as_ref() != now {
            let now = now.cloned();
            if std::mem::replace(&mut self.signed_in_as, now).is_some() {
                self.departed = true;
                self.forget_composers();
            }
        }
    }

    /// Whether an account left since this was last asked. Answered yes once in the process,
    /// whichever window or surface asks first: what is to be cleaned up for the whole process
    /// is cleaned up by it.
    pub(crate) fn take_departed(&mut self) -> bool {
        self.note_departure();
        std::mem::take(&mut self.departed)
    }

    /// [`Self::apply`] without the status: a batch builds one for all its notices.
    fn apply_event(&mut self, event: ClientEvent) -> Option<MessageNotice> {
        self.applied += 1;
        if matches!(
            event,
            ClientEvent::LoggedOut { .. }
                | ClientEvent::QrReady { .. }
                | ClientEvent::AccountSwitched { .. }
        ) {
            self.alarms.signed_out();
        }
        if matches!(event, ClientEvent::AccountSwitched { .. }) {
            self.account_changed = true;
            self.call_notices.clear();
            // Conversation ids repeat across accounts.
            self.watched.clear();
            self.arrivals.1 = None;
        }
        let pending = match &event {
            // A panic here costs the notification, not the message.
            ClientEvent::MessageReceived { conv, message } => {
                zalo_redact::catching(AssertUnwindSafe(|| {
                    PendingNotice::check(&self.state, conv, message)
                }))
                .ok()
                .flatten()
            }
            _ => None,
        };
        let target = match &event {
            ClientEvent::MessageReceived { conv, .. } | ClientEvent::HistoryLoaded { conv, .. } => {
                Some((conv.clone(), self.state.conversation(conv).is_some()))
            }
            _ => None,
        };
        if let ClientEvent::GroupTools(zalor_model::ToolEvent::ReminderDue {
            conv,
            id,
            title,
            emoji,
            at,
        }) = &event
        {
            let now = crate::time_fmt::now();
            let held = reminding::after_quiet(self.quiet, now) != now;
            // Held or said already: the dated things say each once ([`reminding`]).
            let tell = !held && self.state.server_reminder_due(conv, id, *at);
            if !tell {
                self.state.apply(event);
                return None;
            }
            let notice = self
                .reminder_notice(conv, title, emoji, *at)
                .redacted_if_hidden(&self.state);
            let follow_ups = self.state.apply(event);
            self.dispatch_all(follow_ups);
            return Some(notice);
        }
        if let ClientEvent::Contacts(zalor_model::ContactsEvent::RequestReceived(request)) = &event
            && self.state.account().is_some()
            // The same request again (the queue is pulled again after a reconnect).
            && !self
                .state
                .contacts()
                .received()
                .iter()
                .any(|r| r.user == request.user && r.message == request.message)
        {
            let notice = Self::request_notice(request);
            let follow_ups = self.state.apply(event);
            self.dispatch_all(follow_ups);
            return Some(notice);
        }
        let extra = self.extra_notice(&event);
        let ringing = self.ringing_call_id();
        self.collect_call_notice(&event, ringing);
        #[cfg(test)]
        let seam =
            matches!(&event, ClientEvent::Error { message } if message == zalor_model::PANIC_SEAM);
        let follow_ups = self.state.apply(event);
        #[cfg(test)]
        assert!(!seam, "the panic a test asked for");
        if let Some((conv, known)) = target {
            log::debug!(
                "applied messages for {conv} (in the chat list before: {known}): {} in its log, \
                 open conversation {:?}",
                self.state
                    .messages(&conv)
                    .map_or(0, zalor_model::MessageWindow::len),
                self.state.active().map(zalor_model::ConvId::as_str)
            );
        }
        self.dispatch_all(follow_ups);
        let message = pending
            .and_then(|p| zalo_redact::catching(AssertUnwindSafe(|| p.finish(&self.state))).ok());
        if let Some(notice) = &message {
            self.arrivals = (self.arrivals.0 + 1, Some(notice.conv.clone()));
        }
        message.or(extra)
    }

    /// How many new messages from others there have been, and the chat of the newest.
    pub(crate) fn arrivals(&self) -> (u64, Option<&zalor_model::ConvId>) {
        (self.arrivals.0, self.arrivals.1.as_ref())
    }

    /// The notice of a reaction or of today's birthdays ([`crate::extra_notices`]). Birthdays
    /// are announced once a day.
    fn extra_notice(&mut self, event: &ClientEvent) -> Option<MessageNotice> {
        match event {
            ClientEvent::ReactionChanged {
                conv,
                msg,
                user,
                emoji: Some(emoji),
                action,
            } if !action
                .as_deref()
                .is_some_and(|a| self.state.reaction_applied(conv, msg, a)) =>
            {
                crate::extra_notices::reaction(&self.state, conv, msg, user, emoji)
            }
            ClientEvent::Contacts(zalor_model::ContactsEvent::BirthdaysLoaded(list)) => {
                let today = crate::extra_notices::today();
                if self.birthdays_noticed == Some(today) {
                    return None;
                }
                let notice = crate::extra_notices::birthdays(&self.state, list, today)?;
                self.birthdays_noticed = Some(today);
                Some(notice)
            }
            _ => None,
        }
    }

    /// The desktop notice of a due reminder (shown through the same path as messages).
    fn reminder_notice(
        &self,
        conv: &zalor_model::ConvId,
        title: &str,
        emoji: &str,
        at: zalor_model::Timestamp,
    ) -> MessageNotice {
        let c = self.state.conversation(conv);
        let conv_name = c.map_or_else(|| conv.to_string(), |c| c.name.clone());
        let group = c.is_some_and(zalor_model::Conversation::is_group);
        let emoji = if emoji.is_empty() { "⏰" } else { emoji };
        MessageNotice {
            conv: conv.clone(),
            sender_name: if group {
                t("model.reminder").to_owned()
            } else {
                tf("model.reminder_in", &[("conv", &conv_name)])
            },
            sender: None,
            conv_name,
            group,
            preview: format!("{emoji} {title}"),
            ts: at,
            request: false,
            mention: false,
            everyone: false,
            reminder: true,
            msg: None,
            expires_ms: None,
            avatar_url: c.and_then(|c| c.avatar_url.clone()),
            kind: NoticeKind::Message,
            private: false,
            picture: None,
        }
    }

    /// The desktop notice of a friend request that just arrived.
    fn request_notice(request: &zalor_model::FriendRequest) -> MessageNotice {
        let name = if request.name.is_empty() {
            request.user.to_string()
        } else {
            request.name.clone()
        };
        MessageNotice {
            conv: zalor_model::direct_conv_id(&request.user),
            conv_name: name.clone(),
            group: false,
            sender_name: name,
            sender: None,
            preview: request.message.clone(),
            ts: request.at.unwrap_or_else(crate::time_fmt::now),
            request: true,
            mention: false,
            everyone: false,
            reminder: false,
            msg: None,
            expires_ms: None,
            avatar_url: None,
            kind: NoticeKind::Message,
            private: false,
            picture: None,
        }
    }

    /// The id of the incoming call that is ringing, if one is.
    fn ringing_call_id(&self) -> Option<u32> {
        self.state
            .call()
            .filter(|c| c.phase == zalor_model::CallPhase::Incoming && !c.outgoing)
            .and_then(|c| c.call_id)
    }

    /// Notices for a call that starts or stops ringing here. `ringing` is the ringing call
    /// before `event` is applied.
    fn collect_call_notice(&mut self, event: &ClientEvent, ringing: Option<u32>) {
        let notice = match event {
            ClientEvent::CallIncoming {
                call_id,
                conv,
                peer,
                peer_name,
                video,
            } if self.state.call().is_none() && self.state.account().is_some() => {
                let name = self
                    .state
                    .profile(peer)
                    .map(|p| p.display_name.clone())
                    .or_else(|| self.state.conversation(conv).map(|c| c.name.clone()))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| {
                        if peer_name.is_empty() {
                            peer.to_string()
                        } else {
                            peer_name.clone()
                        }
                    });
                CallNotice::Incoming {
                    call_id: *call_id,
                    conv: conv.clone(),
                    peer_name: name,
                    video: *video,
                    group: false,
                }
            }
            ClientEvent::CallUpdate(zalor_model::CallUpdate::GroupIncoming {
                call_id,
                conv,
                title,
                video,
                ..
            }) if self.state.call().is_none() && self.state.account().is_some() => {
                let name = self
                    .state
                    .conversation(conv)
                    .map(|c| c.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| title.clone());
                CallNotice::Incoming {
                    call_id: *call_id,
                    conv: conv.clone(),
                    peer_name: name,
                    video: *video,
                    group: true,
                }
            }
            ClientEvent::CallEnded {
                call_id: Some(id),
                outgoing: false,
                outcome,
                ..
            } if ringing == Some(*id) || ringing.is_none() => {
                let text = match outcome {
                    zalor_model::CallOutcome::Missed => t("call.missed"),
                    zalor_model::CallOutcome::Declined => t("call.declined"),
                    _ => t("call.ended"),
                };
                CallNotice::Over {
                    call_id: *id,
                    text: text.to_owned(),
                }
            }
            ClientEvent::CallPhase { call_id, phase, .. }
                if ringing == Some(*call_id) && *phase != zalor_model::CallPhase::Incoming =>
            {
                CallNotice::Over {
                    call_id: *call_id,
                    text: t("call.answered").to_owned(),
                }
            }
            _ => return,
        };
        let mut notice = notice;
        // A hidden chat rings without saying who calls.
        if let CallNotice::Incoming {
            conv, peer_name, ..
        } = &mut notice
            && self.state.is_hidden(conv)
        {
            "Zalo".clone_into(peer_name);
        }
        self.call_notices.push(notice);
    }

    /// When the reminders are next to be looked at (in the past when one is overdue); `None`
    /// while there is nothing to remind of, and in the background.
    pub fn next_reminder(
        &self,
        now: zalor_model::Timestamp,
        today: zalor_model::contacts::Date,
    ) -> Option<zalor_model::Timestamp> {
        if self.background {
            return None;
        }
        let birthday = crate::extra_notices::next_birthday_ahead(
            &self.state,
            today,
            self.state.organizer().birthday_days_before,
            self.birthdays_ahead_noticed,
        );
        self.state
            .next_task_reminder(now)
            .into_iter()
            .chain(self.state.next_snooze())
            .chain(self.state.next_planned().map(zalor_model::Timestamp))
            .chain(
                self.state
                    .next_planner_reminder(&crate::time_fmt::offset_at)
                    // Held and overdue: looked at again in a minute.
                    .map(|at| {
                        if at <= now && self.planner_held(now) {
                            zalor_model::Timestamp(now.millis() + 60_000)
                        } else {
                            at
                        }
                    }),
            )
            .chain(crate::catch_up_notice::next(&self.state))
            .chain(birthday)
            .min()
            .map(|at| {
                let at_or_now = at.max(now);
                let later = reminding::after_quiet(self.quiet, at_or_now);
                if later == at_or_now { at } else { later }
            })
    }

    /// Whether a reminder thread is there to give what falls due.
    pub(crate) fn reminds(&self) -> bool {
        self.reminders.is_some()
    }

    /// Call after a change that may move the next reminder: tells the reminder thread.
    pub(crate) fn reschedule(&mut self) {
        self.state.planner_stamp(crate::time_fmt::now());
        self.sync_alarms(false);
        if self.reminders.is_none() {
            return;
        }
        let next = self.next_reminder(crate::time_fmt::now(), crate::extra_notices::today());
        if next != self.scheduled {
            self.scheduled = next;
            if let Some(tx) = &self.reminders {
                // A reminder thread that is gone has nothing to be told.
                let _ = tx.send(next);
            }
        }
    }

    /// The local reminders that have come due: to-do tasks and birthdays ahead. Nothing is
    /// asked of Zalo.
    pub fn due_notices(&mut self, now: zalor_model::Timestamp) -> Vec<MessageNotice> {
        if self.state.account().is_none() || reminding::after_quiet(self.quiet, now) != now {
            return Vec::new();
        }
        self.state.planner_stamp(now);
        let days = self.state.organizer().birthday_days_before;
        let mut notices: Vec<MessageNotice> = self
            .state
            .take_task_reminders(now)
            .into_iter()
            .map(|task| self.task_notice(&task))
            .collect();
        let planned = self.state.run_planned(now);
        self.dispatch_all(planned);
        notices.extend(self.planned_notices(now));
        for due in self.state.take_due_snoozes(now) {
            notices.push(self.snooze_notice(&due));
        }
        if !self.planner_held(now) {
            let zone = &crate::time_fmt::offset_at;
            for due in self.state.take_planner_reminders(now, zone) {
                notices.push(self.planner_notice(&due));
            }
        }
        let muted = |conv: &zalor_model::ConvId| self.mutes.is_muted(conv.as_str(), now.millis());
        let mut notices = reminding::gather(notices, muted, now);
        notices.extend(crate::catch_up_notice::due(
            &mut self.state,
            &self.mutes,
            now,
        ));
        let today = crate::extra_notices::today();
        if days > 0
            && self.birthdays_ahead_noticed != Some(today)
            && let Some(notice) = crate::extra_notices::birthdays_ahead(&self.state, today, days)
        {
            self.birthdays_ahead_noticed = Some(today);
            notices.push(notice);
        }
        notices
    }

    /// The notice of a snooze that is over: the message it was about when that is still here.
    fn snooze_notice(&self, due: &zalor_model::DueSnooze) -> MessageNotice {
        let said = due.msg.as_ref().and_then(|msg| {
            let m = self.state.messages(&due.conv)?.by_server_id(msg)?;
            if matches!(m.body, zalor_model::MessageBody::Recalled) {
                return None;
            }
            // Its words go from the notification when the message goes.
            let ttl = self.state.message_ttl(m);
            let gone = (ttl > 0).then(|| m.ts.millis().saturating_add(ttl));
            Some((m.body.preview_text(), msg.clone(), gone))
        });
        let (text, msg, expires_ms) = match said {
            Some((text, msg, gone)) => (text, Some(msg), gone),
            None => (t("snooze.due_body").to_owned(), None, None),
        };
        let mut notice = self.reminder_notice(&due.conv, &text, "⏰", due.at);
        (notice.msg, notice.expires_ms) = (msg, expires_ms);
        t("snooze.notice").clone_into(&mut notice.sender_name);
        if !notice.group {
            notice.sender_name.clone_from(&notice.conv_name);
        }
        notice.kind = NoticeKind::Snooze;
        notice.redacted_if_hidden(&self.state)
    }

    /// A notification for each planned message that became held. It names why, never its
    /// words; nothing at all for a hidden chat.
    fn planned_notices(&mut self, now: zalor_model::Timestamp) -> Vec<MessageNotice> {
        let held = self.state.take_held_planned();
        if let Some(save) = self.state.writing_flush() {
            self.dispatch(save);
        }
        held.iter()
            .map(|p| {
                let mut notice = self.reminder_notice(&p.conv, "", "", now);
                notice.conv_name = self
                    .state
                    .conversation(&p.conv)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                t("writing.notice_title").clone_into(&mut notice.sender_name);
                notice.preview = crate::writing::panel::status(&self.state, p);
                notice.redacted_if_hidden(&self.state)
            })
            .collect()
    }

    fn task_notice(&self, task: &zalor_model::Task) -> MessageNotice {
        let conv = task
            .conv
            .clone()
            .unwrap_or_else(|| zalor_model::direct_conv_id(&task.creator));
        let at = zalor_model::Timestamp(task.due.unwrap_or_default());
        let mut notice = self.reminder_notice(&conv, &task.content, "✅", at);
        t("todo.due_notice").clone_into(&mut notice.sender_name);
        notice.redacted_if_hidden(&self.state)
    }

    /// Call notices collected since the last call.
    pub fn take_call_notices(&mut self) -> Vec<CallNotice> {
        std::mem::take(&mut self.call_notices)
    }

    /// Runs a call intent of the model on behalf of the UI or the desktop (a notification
    /// button) and dispatches its command. Returns whether there was one.
    pub fn call_intent(&mut self, f: impl FnOnce(&mut State) -> Option<Command>) -> bool {
        let command = f(&mut self.state);
        let sent = command.is_some();
        self.dispatch_all(command);
        sent
    }

    /// [`Self::apply`] in a batch: notices of an account that another takes over from are
    /// dropped.
    fn apply_noting(&mut self, event: ClientEvent, notices: &mut Vec<MessageNotice>) {
        if matches!(event, ClientEvent::AccountSwitched { .. }) {
            notices.clear();
        }
        notices.extend(self.apply_caught(event));
    }

    /// Whether an account change was applied since the last call.
    pub fn take_account_changed(&mut self) -> bool {
        std::mem::take(&mut self.account_changed)
    }

    /// [`Self::apply`] for the queue of events: a panic costs that event, not the model. The
    /// model is locked and stays usable, and a message that panics is undone and set aside by
    /// the state itself ([`State::take_rejected`]).
    fn apply_caught(&mut self, event: ClientEvent) -> Option<MessageNotice> {
        let applied = zalo_redact::catching(AssertUnwindSafe(|| self.apply_event(event)));
        // For the log, which animates a reaction only while it is new.
        self.state.stamp_reaction_bursts(crate::time_fmt::now());
        applied.unwrap_or_else(|_| {
            log::warn!("an event could not be applied");
            self.state.repair();
            None
        })
    }

    /// Applies `first` and then queued events until the batch cap or an empty queue.
    fn apply_batch(
        &mut self,
        first: Option<ClientEvent>,
        events: &Receiver<ClientEvent>,
        notices: &mut Vec<(MessageNotice, ShellStatus)>,
    ) -> Pump {
        let mut pump = Pump {
            applied: 0,
            more_pending: false,
            disconnected: false,
        };
        self.attend_to_the_lock();
        let cap = self.max_events_per_batch.max(1);
        let mut arrived = Vec::new();
        if let Some(event) = first {
            pump.applied += 1;
            self.apply_noting(event, &mut arrived);
        }
        // Also bounded in time: a burst of heavy events (history pages during a sync) must not
        // hold the lock the UI draws under for longer than a frame's slice.
        let started = Instant::now();
        let mut drained = false;
        while pump.applied < cap && started.elapsed() < MAX_BATCH_TIME {
            match events.try_recv() {
                Ok(event) => {
                    pump.applied += 1;
                    self.apply_noting(event, &mut arrived);
                }
                Err(TryRecvError::Empty) => {
                    drained = true;
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    drained = true;
                    pump.disconnected = true;
                    self.client_gone = true;
                    break;
                }
            }
        }
        pump.more_pending = !drained;
        self.look_at_account();
        #[cfg(any(target_os = "android", test))]
        crate::shell::phone::model_changed(&self.state);
        arrived.extend(self.planned_notices(crate::time_fmt::now()));
        if !arrived.is_empty() {
            let status = self.status();
            notices.extend(arrived.into_iter().map(|notice| (notice, status.clone())));
        }
        pump
    }
}

/// The model shared by the model thread and the UI.
#[derive(Clone)]
pub struct SharedModel(Arc<Mutex<ModelCore>>);

impl SharedModel {
    /// A signed-out model. With `auto_start_login`, it asks for a QR code right away.
    pub fn new(commands: Box<dyn CommandSink>, options: &ModelOptions) -> Self {
        let mut core = ModelCore {
            state: State::new(),
            commands,
            max_events_per_batch: options.max_events_per_batch,
            trimmed_at: None,
            accounts: crate::app::account_watch::AccountWatch::default(),
            signed_in_as: None,
            departed: false,
            composers: super::composers::Composers::default(),
            birthdays_noticed: None,
            birthdays_ahead_noticed: None,
            mutes: crate::mute::MuteList::default(),
            mute_exceptions: crate::mute::ExceptionList::new(),
            reminders: None,
            scheduled: None,
            quiet: crate::app_prefs::DoNotDisturb::default(),
            hold: None,
            alarms: reminding::Alarms::default(),
            client_gone: false,
            wishes: crate::host::handoff::Wishes::default(),
            visible: false,
            focused: false,
            background: false,
            went_to_background: false,
            in_view: true,
            call_notices: Vec::new(),
            account_changed: false,
            video: options.video.clone(),
            watched: Vec::new(),
            arrivals: (0, None),
            applied: 0,
            unread_cache: std::cell::RefCell::new(None),
        };
        // No window yet: nobody is reading.
        core.set_presence(false, false);
        if options.auto_start_login {
            let command = core.state.start_qr_login();
            core.dispatch(command);
        }
        Self(Arc::new(Mutex::new(core)))
    }

    /// Locks the model. A panic elsewhere while it was locked does not make it unusable.
    pub fn lock(&self) -> MutexGuard<'_, ModelCore> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies queued events (up to the batch cap) on the calling thread and returns their
    /// notices. [`ModelThread`] does this on its own thread; tests call it directly.
    pub fn pump(
        &self,
        events: &Receiver<ClientEvent>,
        notices: &mut Vec<(MessageNotice, ShellStatus)>,
    ) -> Pump {
        self.lock().apply_batch(None, events, notices)
    }
}

#[path = "reminding.rs"]
mod reminding;

/// The longest the reminder thread sleeps while a reminder is set: its timer does not run while
/// the computer sleeps, and the clock can be changed.
const MAX_REMINDER_SLEEP: Duration = Duration::from_mins(5);

type SharedSink = Arc<Mutex<Box<dyn NoticeSink>>>;

/// Gives the local reminders when they fall due, also with no window. Sleeps until the next one,
/// or until the model says it moved; ends when the model thread drops its sender.
fn remind(
    model: &SharedModel,
    moved: &Receiver<Option<zalor_model::Timestamp>>,
    sink: &SharedSink,
) {
    let mut next: Option<zalor_model::Timestamp> = None;
    let mut fired = false;
    loop {
        let got = match next {
            None => moved.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => {
                let ms = u64::try_from(at.millis() - crate::time_fmt::now().millis()).unwrap_or(0);
                // Never a busy loop, should something stay overdue.
                let floor = if fired { 1_000 } else { 0 };
                let wait = Duration::from_millis(ms.max(floor)).min(MAX_REMINDER_SLEEP);
                moved.recv_timeout(wait)
            }
        };
        fired = false;
        match got {
            Ok(at) => next = at,
            // The clock or the time zone may have changed, or the computer slept.
            Err(RecvTimeoutError::Timeout) => {
                let mut core = model.lock();
                next = core.next_reminder(crate::time_fmt::now(), crate::extra_notices::today());
                core.scheduled = next;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let now = crate::time_fmt::now();
        if next.is_none_or(|at| at > now) {
            continue;
        }
        fired = true;
        let (due, status) = {
            let mut core = model.lock();
            let due = core.due_notices(now);
            core.sync_alarms(!due.is_empty());
            next = core.next_reminder(now, crate::extra_notices::today());
            core.scheduled = next;
            (due, core.status())
        };
        let mut sink = sink.lock().unwrap_or_else(PoisonError::into_inner);
        for notice in due {
            sink.message_arrived(notice.tidied(), &status);
        }
    }
}

/// How often [`State::trim_idle_chats`] runs, in ms: a chat stays whole for at least this
/// long after it was open.
const TRIM_EVERY_MS: i64 = 30 * 60 * 1000;

impl ModelCore {
    /// Trims the chats nobody looks at, when it is time. Asked with each batch of events, so
    /// it wakes nothing up: without events nothing grows.
    fn trim_if_due(&mut self, now: i64) {
        // A clock set back does not stop it.
        let at = *self.trimmed_at.get_or_insert(now);
        if (now - at).abs() < TRIM_EVERY_MS {
            return;
        }
        self.trimmed_at = Some(now);
        let gone = self.state.trim_idle_chats();
        if gone > 0 {
            log::debug!("let go of {gone} old message(s) of idle chats");
        }
    }
}

/// The thread that applies client events to a [`SharedModel`].
pub struct ModelThread {
    handle: JoinHandle<()>,
}

impl ModelThread {
    /// Starts applying `events`. The thread ends when the client side drops its sender.
    pub fn spawn(
        model: SharedModel,
        events: Receiver<ClientEvent>,
        waker: Waker,
        notices: Option<Box<dyn NoticeSink>>,
    ) -> std::io::Result<Self> {
        let notices: Option<SharedSink> = notices.map(|sink| Arc::new(Mutex::new(sink)));
        if let Some(sink) = &notices {
            let (tx, moved) = std::sync::mpsc::channel();
            let (shared, sink) = (model.clone(), sink.clone());
            thread::Builder::new()
                .name("zalor-reminders".into())
                .spawn(move || remind(&shared, &moved, &sink))?;
            let mut core = model.lock();
            core.reminders = Some(tx);
            core.reschedule();
        }
        let handle = thread::Builder::new()
            .name("zalor-model".into())
            .spawn(move || {
                let mut batch = Vec::new();
                let mut tone = None;
                loop {
                    // Woken for the next disappearing message too, so that its notification
                    // goes with no window drawing.
                    let due = notices
                        .is_some()
                        .then(|| model.lock().state().next_vanish_ms())
                        .flatten();
                    let first = match due {
                        Some(at) => {
                            let wait = at.saturating_sub(crate::time_fmt::now().millis()).max(1);
                            events.recv_timeout(Duration::from_millis(wait.unsigned_abs()))
                        }
                        None => events.recv().map_err(RecvTimeoutError::from),
                    };
                    let first = match first {
                        Ok(event) => Some(event),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => {
                            let mut core = model.lock();
                            core.client_gone = true;
                            core.reminders = None;
                            drop(core);
                            waker.wake();
                            log::debug!("model thread finished");
                            return;
                        }
                    };
                    let (pump, calls, status, now_tone, gone, unsent, changed) = {
                        let mut core = model.lock();
                        let pump = core.apply_batch(first, &events, &mut batch);
                        core.trim_if_due(crate::time_fmt::now().millis());
                        if notices.is_some() {
                            let now = crate::time_fmt::now().millis();
                            let purge = core.state_mut().sweep_vanished(now);
                            core.dispatch_all(purge);
                        }
                        core.reschedule();
                        let now_tone = CallTone::of(core.state());
                        let gone = core.state_mut().take_withdrawn();
                        let changed = core.take_account_changed();
                        (
                            pump,
                            core.take_call_notices(),
                            core.status(),
                            now_tone,
                            gone,
                            core.state().outbox_stuck(),
                            changed,
                        )
                    };
                    if let Some(sink) = &notices {
                        let mut sink = sink.lock().unwrap_or_else(PoisonError::into_inner);
                        if changed {
                            sink.account_changed();
                        }
                        for (notice, status) in batch.drain(..) {
                            sink.message_arrived(notice.tidied(), &status);
                        }
                        if !gone.is_empty() {
                            sink.withdrawn(&gone);
                        }
                        for notice in calls {
                            sink.call(notice.tidied(), &status);
                        }
                        sink.batch_applied(&status);
                        sink.unsent(unsent, &status);
                        // A call placed or answered in the window changes the state before
                        // the client says anything; its next event brings us here.
                        if now_tone != tone {
                            tone.clone_from(&now_tone);
                            sink.call_tone(now_tone);
                        }
                    }
                    batch.clear();
                    waker.wake();
                    if pump.disconnected {
                        model.lock().reminders = None;
                        log::debug!("model thread finished");
                        return;
                    }
                    if pump.more_pending {
                        // The mutex is not fair: let a waiting UI frame take the lock before the
                        // next batch does.
                        thread::yield_now();
                    }
                }
            })?;
        Ok(Self { handle })
    }

    /// Waits up to `timeout` for the thread to finish. Returns whether it did.
    pub fn join(self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !self.handle.is_finished() {
            if Instant::now() >= deadline {
                log::warn!("model thread did not stop within {timeout:?}; leaving it");
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
        self.handle.join().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use zalor_model::{
        Account, ConnectionState, ConvId, Conversation, ConversationKind, IncomingMessage,
        MessageBody, MsgId, Timestamp, UserId,
    };

    use super::*;
    use crate::wiring::event_channel;

    /// A panic while the model is locked leaves it unlocked and usable, undoes what the
    /// message had changed, and the events behind it are applied.
    #[test]
    fn a_panic_under_the_lock_costs_one_event() {
        let (shared, _commands) = model(100);
        let (tx, rx) = event_channel();
        let message = |id: &str, text: &str| ClientEvent::MessageReceived {
            conv: ConvId::new("a"),
            message: IncomingMessage {
                server_id: MsgId::new(id),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1_000),
                body: MessageBody::Text(text.into()),
                reactions: zalor_model::Reactions::default(),
            },
        };
        tx.send(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        tx.send(message("1", "hi"));
        // Halfway through: the row already counts it.
        tx.send(message("2", zalor_model::PANIC_SEAM));
        // Outside the message's own guard, after the state took the event.
        tx.send(ClientEvent::Error {
            message: zalor_model::PANIC_SEAM.into(),
        });
        tx.send(message("3", "again"));
        let mut notices = Vec::new();
        // A batch also ends after its time slice, and a panic with a backtrace is slow.
        let mut applied = 0;
        loop {
            let pump = shared.pump(&rx, &mut notices);
            applied += pump.applied;
            if !pump.more_pending {
                break;
            }
        }
        assert_eq!(applied, 5);
        assert!(!shared.0.is_poisoned());
        let mut core = shared.lock();
        let held = core.state().messages(&ConvId::new("a")).unwrap().len();
        assert_eq!(held, 2);
        assert_eq!(core.state().conversations().next().unwrap().unread, 2);
        assert_eq!(core.state_mut().take_rejected().len(), 1);
    }

    fn model(cap: usize) -> (SharedModel, mpsc::Receiver<Command>) {
        let (tx, rx) = mpsc::channel();
        let model = SharedModel::new(
            Box::new(tx),
            &ModelOptions {
                max_events_per_batch: cap,
                auto_start_login: true,
                ..ModelOptions::default()
            },
        );
        (model, rx)
    }

    fn signed_in_with(tx: &crate::EventSink, convs: &[(&str, u32)]) {
        tx.send(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        tx.send(ClientEvent::ConversationsLoaded(
            convs
                .iter()
                .map(|(id, unread)| {
                    let mut c = Conversation::new(
                        ConvId::new(*id),
                        ConversationKind::Direct {
                            peer: UserId::new(*id),
                        },
                        *id,
                    );
                    c.unread = *unread;
                    c
                })
                .collect(),
        ));
    }

    fn message(id: &str, sender: &str) -> IncomingMessage {
        IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(1_700_000_000_000),
            body: MessageBody::Text("Ăn cơm chưa?".into()),
            reactions: zalor_model::Reactions::default(),
        }
    }

    /// The unread figures are counted once per change, not once per look.
    #[test]
    fn status_counts_again_only_after_a_change() {
        let (model, _commands) = model(64);
        let (tx, rx) = event_channel();
        signed_in_with(&tx, &[("an", 2), ("binh", 1)]);
        model.pump(&rx, &mut Vec::new());
        let mut core = model.lock();
        let first = core.status();
        assert_eq!(first.unread, 3);
        assert!(Arc::ptr_eq(
            &first.unread_convs,
            &core.status().unread_convs
        ));
        // An intent without an event.
        let commands = core.state_mut().mark_conversation_read(&ConvId::new("an"));
        core.dispatch_all(commands);
        assert_eq!(core.status().unread, 1);
        core.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("binh"),
            message: message("1", "binh"),
        });
        assert_eq!(core.status().unread, 2);
    }

    /// A repeat (the queue is pulled again) is not announced: not a message already there, a
    /// recalled one, or a friend request already listed.
    #[test]
    fn repeats_are_not_announced() {
        let (model, _commands) = model(64);
        let (tx, rx) = event_channel();
        signed_in_with(&tx, &[("an", 0)]);
        model.pump(&rx, &mut Vec::new());
        let mut core = model.lock();
        let received = |id| ClientEvent::MessageReceived {
            conv: ConvId::new("an"),
            message: message(id, "an"),
        };
        assert!(core.apply(received("1")).is_some());
        assert!(core.apply(received("1")).is_none());
        core.apply(ClientEvent::MessageRecalled {
            conv: ConvId::new("an"),
            msg: MsgId::new("2"),
        });
        assert!(core.apply(received("2")).is_none());

        let request = || {
            ClientEvent::Contacts(zalor_model::ContactsEvent::RequestReceived(
                zalor_model::FriendRequest {
                    user: UserId::new("u9"),
                    name: "Chín".into(),
                    avatar_url: None,
                    message: "chào".into(),
                    at: None,
                    source: None,
                },
            ))
        };
        assert!(core.apply(request()).is_some());
        assert!(core.apply(request()).is_none());
    }

    fn task_due(id: &str, due: i64) -> zalor_model::Task {
        zalor_model::Task {
            id: id.into(),
            creator: UserId::new("me"),
            assignees: Vec::new(),
            watchers: Vec::new(),
            content: "Nộp báo cáo".into(),
            description: String::new(),
            due: Some(due),
            date_type: 0,
            status: zalor_model::TodoStatus::Waiting,
            updated: 0,
            conv: None,
            msg_id: None,
            schedule: None,
        }
    }

    fn stored(tasks: Vec<zalor_model::Task>) -> ClientEvent {
        ClientEvent::Todo(zalor_model::TodoEvent::Stored(tasks))
    }

    #[test]
    fn nothing_is_scheduled_without_a_reminder_or_in_the_background() {
        let (model, _commands) = model(64);
        let (tx, rx) = event_channel();
        signed_in_with(&tx, &[("an", 0)]);
        model.pump(&rx, &mut Vec::new());
        let mut core = model.lock();
        let now = crate::time_fmt::now();
        let today = crate::extra_notices::today();
        assert_eq!(core.next_reminder(now, today), None);
        core.apply(stored(vec![task_due("t", now.millis() + 7_200_000)]));
        assert!(core.next_reminder(now, today) > Some(now));
        core.set_background(true);
        assert_eq!(core.next_reminder(now, today), None);
    }

    struct Heard(mpsc::Sender<String>);

    impl NoticeSink for Heard {
        fn message_arrived(&mut self, notice: MessageNotice, _status: &ShellStatus) {
            let _ = self.0.send(notice.preview);
        }
    }

    /// A due task is announced with no window, and Zalo is asked for nothing.
    #[test]
    fn the_reminder_thread_gives_a_due_task_without_asking_for_the_board() {
        let (model, commands) = model(64);
        let (tx, rx) = event_channel();
        let (notices, shown) = mpsc::channel();
        let thread = ModelThread::spawn(
            model.clone(),
            rx,
            Waker::default(),
            Some(Box::new(Heard(notices))),
        )
        .unwrap();
        signed_in_with(&tx, &[("an", 0)]);
        let now = crate::time_fmt::now().millis();
        tx.send(stored(vec![task_due("t", now + 60_000)]));
        let said = shown.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(said.contains("Nộp báo cáo"), "{said}");
        assert!(
            commands.try_iter().all(|c| !matches!(c, Command::Todo(_))),
            "the board is read only when it is opened"
        );
        drop(tx);
        assert!(thread.join(Duration::from_secs(10)));
    }

    #[test]
    fn starts_qr_login_without_a_window() {
        let (model, commands) = model(8);
        assert_eq!(commands.try_recv(), Ok(Command::StartQrLogin));
        let core = model.lock();
        assert!(!core.state().is_attended());
        assert!(!core.status().visible);
    }

    #[test]
    fn a_reaction_applied_here_is_told_when_it_arrived() {
        let (model, _commands) = model(64);
        let conv = ConvId::new("a");
        let mut core = model.lock();
        for event in [
            ClientEvent::LoggedIn(zalor_model::Account {
                user_id: zalor_model::UserId::new("me"),
                display_name: "Me".into(),
                phone: None,
                avatar_url: None,
            }),
            ClientEvent::MessageReceived {
                conv: conv.clone(),
                message: zalor_model::IncomingMessage {
                    server_id: zalor_model::MsgId::new("m1"),
                    local_id: None,
                    sender: zalor_model::UserId::new("lan"),
                    ts: zalor_model::Timestamp(1),
                    body: zalor_model::MessageBody::Text("hi".into()),
                    reactions: zalor_model::Reactions::default(),
                },
            },
            ClientEvent::ReactionChanged {
                conv,
                msg: zalor_model::MsgId::new("m1"),
                user: zalor_model::UserId::new("lan"),
                emoji: Some("x".into()),
                action: None,
            },
        ] {
            core.apply(event);
        }
        assert_eq!(core.state.reaction_burst_count(), 1);
        assert!(core.state.reaction_bursts_since(0).all(|b| b.at.is_some()));
    }

    #[test]
    fn pump_is_bounded_per_batch() {
        let (model, _commands) = model(64);
        let (tx, rx) = event_channel();
        for _ in 0..150 {
            tx.send(ClientEvent::Connection(ConnectionState::Online));
        }
        let mut notices = Vec::new();
        let first = model.pump(&rx, &mut notices);
        assert_eq!((first.applied, first.more_pending), (64, true));
        assert_eq!(model.pump(&rx, &mut notices).applied, 64);
        let last = model.pump(&rx, &mut notices);
        assert_eq!((last.applied, last.more_pending), (22, false));
        drop(tx);
        assert!(model.pump(&rx, &mut notices).disconnected);
        assert!(model.lock().client_gone());
    }

    /// The window is closed to the tray with a conversation open: a message there counts as
    /// unread and becomes a notice, with a status that says nobody is looking.
    #[test]
    fn messages_in_the_open_chat_count_while_closed() {
        let (model, commands) = model(1024);
        let (tx, rx) = event_channel();
        signed_in_with(&tx, &[("lan", 0)]);
        let mut notices = Vec::new();
        model.pump(&rx, &mut notices);
        let lan = ConvId::new("lan");
        {
            let mut core = model.lock();
            core.set_presence(true, true);
            let open = core.state_mut().open_conversation(&lan);
            core.dispatch_all(open);
            // Closed to the tray.
            core.set_presence(false, false);
        }
        commands.try_iter().for_each(drop);

        tx.send(ClientEvent::MessageReceived {
            conv: lan.clone(),
            message: message("m1", "lan"),
        });
        model.pump(&rx, &mut notices);
        assert_eq!(notices.len(), 1);
        let (notice, status) = &notices[0];
        assert_eq!(notice.conv, lan);
        assert!(!status.attended());
        assert_eq!(status.unread, 1);
        assert_eq!(status.active.as_ref(), Some(&lan));
        assert!(
            !commands
                .try_iter()
                .any(|c| matches!(c, Command::MarkRead { .. })),
            "no read receipt while closed"
        );

        // Shown and focused again: read, with one receipt.
        model.lock().set_presence(true, true);
        assert_eq!(model.lock().status().unread, 0);
        assert_eq!(
            commands.try_iter().collect::<Vec<_>>(),
            [Command::MarkRead {
                conv: lan,
                up_to: MsgId::new("m1")
            }]
        );
    }

    /// Shown but not focused does not count as reading.
    #[test]
    fn visible_without_focus_is_not_attended() {
        let (model, _commands) = model(1024);
        let mut core = model.lock();
        core.set_presence(true, false);
        assert!(!core.state().is_attended());
        assert!(core.status().visible && !core.status().attended());
        // Focus without visibility is not reported.
        core.set_presence(false, true);
        assert!(!core.status().focused);
    }

    #[test]
    fn model_thread_applies_and_notifies_without_a_ui() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Count(Arc<AtomicUsize>);
        impl NoticeSink for Count {
            fn message_arrived(&mut self, _notice: MessageNotice, status: &ShellStatus) {
                assert!(!status.attended());
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let (model, _commands) = model(1024);
        let (tx, rx) = event_channel();
        let seen = Arc::new(AtomicUsize::new(0));
        let thread = ModelThread::spawn(
            model.clone(),
            rx,
            Waker::new(),
            Some(Box::new(Count(seen.clone()))),
        )
        .unwrap();
        signed_in_with(&tx, &[("a", 2)]);
        tx.send(ClientEvent::MessageReceived {
            conv: ConvId::new("a"),
            message: message("m1", "a"),
        });
        drop(tx);
        assert!(thread.join(Duration::from_secs(5)));
        assert_eq!(seen.load(Ordering::SeqCst), 1);
        let core = model.lock();
        assert_eq!(core.status().unread, 3);
        assert!(core.client_gone());
    }

    #[test]
    fn incoming_calls_become_call_notices() {
        let (model, _commands) = model(1024);
        let (tx, rx) = event_channel();
        signed_in_with(&tx, &[("u:lan", 0)]);
        let ring = |id| ClientEvent::CallIncoming {
            call_id: id,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("u:lan"),
            peer_name: "Lan (call)".into(),
            video: false,
        };
        tx.send(ring(1));
        model.pump(&rx, &mut Vec::new());
        let mut core = model.lock();
        assert_eq!(
            core.take_call_notices(),
            [CallNotice::Incoming {
                call_id: 1,
                conv: ConvId::new("u:lan"),
                peer_name: "u:lan".into(),
                video: false,
                group: false,
            }]
        );
        // Answered here: the notification goes.
        assert!(core.call_intent(State::answer_call));
        core.apply(ClientEvent::CallPhase {
            call_id: 1,
            phase: zalor_model::CallPhase::Connecting,
            at: Timestamp(0),
        });
        assert!(core.take_call_notices().is_empty(), "no longer ringing");
        core.apply(ClientEvent::CallEnded {
            call_id: Some(1),
            conv: ConvId::new("u:lan"),
            peer: UserId::new("u:lan"),
            outgoing: false,
            video: false,
            outcome: zalor_model::CallOutcome::Completed,
            duration_s: 3,
            ts: Timestamp(0),
        });
        core.take_call_notices();
        // Rings, then the caller gives up.
        core.apply(ring(2));
        core.apply(ClientEvent::CallEnded {
            call_id: Some(2),
            conv: ConvId::new("u:lan"),
            peer: UserId::new("u:lan"),
            outgoing: false,
            video: false,
            outcome: zalor_model::CallOutcome::Missed,
            duration_s: 0,
            ts: Timestamp(0),
        });
        let notices = core.take_call_notices();
        assert_eq!(
            notices.last(),
            Some(&CallNotice::Over {
                call_id: 2,
                text: "Missed call".into()
            })
        );
    }

    /// A group call ringing here becomes a call notice for the group, so the desktop applies
    /// the call switch and the group's mute to it.
    #[test]
    fn group_calls_become_call_notices() {
        let (model, _commands) = model(1024);
        let (tx, rx) = event_channel();
        signed_in_with(&tx, &[("u:lan", 0)]);
        tx.send(ClientEvent::CallUpdate(
            zalor_model::CallUpdate::GroupIncoming {
                call_id: 9,
                conv: ConvId::new("g:team"),
                title: "Team".into(),
                inviter: "Lan".into(),
                video: true,
                members: Vec::new(),
            },
        ));
        model.pump(&rx, &mut Vec::new());
        let mut core = model.lock();
        assert_eq!(
            core.take_call_notices(),
            [CallNotice::Incoming {
                call_id: 9,
                conv: ConvId::new("g:team"),
                peer_name: "Team".into(),
                video: true,
                group: true,
            }]
        );
    }
    /// With no window drawing and no further event, the model thread still takes a message
    /// out when its time is up and says so to the notifier.
    #[test]
    fn a_disappearing_message_is_withdrawn_with_no_window() {
        struct Gone(mpsc::Sender<Vec<(ConvId, MsgId)>>);
        impl NoticeSink for Gone {
            fn message_arrived(&mut self, _: MessageNotice, _: &ShellStatus) {}
            fn withdrawn(&mut self, gone: &[(ConvId, MsgId)]) {
                let _ = self.0.send(gone.to_vec());
            }
        }
        let (model, _commands) = model(1024);
        let (tx, rx) = event_channel();
        signed_in_with(&tx, &[("u:lan", 0)]);
        let mut message = message("m1", "u:lan");
        message.ts = crate::time_fmt::now();
        tx.send(ClientEvent::MessageReceived {
            conv: ConvId::new("u:lan"),
            message,
        });
        tx.send(ClientEvent::Vanish(zalor_model::VanishEvent::MessageTtls(
            vec![(MsgId::new("m1"), 200)],
        )));
        let (gone_tx, gone) = mpsc::channel();
        let thread = ModelThread::spawn(model, rx, Waker::new(), Some(Box::new(Gone(gone_tx))));
        let told = gone.recv_timeout(Duration::from_secs(60)).unwrap();
        assert_eq!(told, [(ConvId::new("u:lan"), MsgId::new("m1"))]);
        drop(tx);
        assert!(thread.unwrap().join(Duration::from_secs(60)));
    }
}
