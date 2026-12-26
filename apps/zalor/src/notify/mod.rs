//! Desktop notifications for new messages.
//!
//! The model thread hands [`MessageNotice`]s to a [`Notifier`] thread ([`NoticeSink`]), whether or
//! not the window exists. That thread decides whether to show them (`should_notify`), coalesces
//! bursts ([`Coalescer`]) and shows them through `notify-rust`. Showing never runs on the UI or
//! model thread, because a D-Bus round trip (or its timeout when no notification daemon runs)
//! must not stall either.
//!
//! Clicking a notification opens the window (creating it if it was closed to the tray) and its
//! conversation on Linux, where the XDG notification spec reports the default action over D-Bus. notify-rust does not report clicks on Windows or macOS;
//! there a click only brings the app forward the way the OS does it.

mod coalesce;
pub mod dbus;
pub mod dock;
pub(crate) mod rules;
pub mod sound;
mod toaster;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Instant;

use zalor_model::{ConvId, MsgId};
use zalor_ui::desktop_prefs::{KindSounds, SoundChoice};
use zalor_ui::notify_rules::notice_wanted;
pub use zalor_ui::notify_rules::{Toast, call_content, newly_read};
use zalor_ui::{CallNotice, CallTone, MessageNotice, NoticeKind, NoticeSink, ShellStatus};

pub use coalesce::{CoalesceLimits, Coalescer};
#[cfg(test)]
pub use rules::should_notify;
pub use rules::{Clock, notice_allowed, silenced_by_system, tone_allowed};
pub(crate) use toaster::on_this_day;
pub use toaster::{DESKTOP_ENTRY, SystemToaster};

use rules::call_allowed;
use sound::Tone;

use crate::settings::{Settings, SharedSettings};

/// How one toast is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShowOptions {
    /// Put the message text in the notification.
    pub preview: bool,
    /// The sound of this kind of notification. The server plays [`SoundChoice::Chime`] as its
    /// own message sound when it can, else zalor does.
    pub sound: SoundChoice,
}

/// Shows toasts. The real one uses notify-rust; tests record.
pub trait Toaster: Send + 'static {
    fn show(&mut self, toast: &Toast, options: ShowOptions);

    /// Something was notified: ask for the user's attention on the window too, once for a
    /// batch of toasts.
    fn attention(&mut self) {}

    /// Plays a notification sound, once for a batch of toasts, unless the server plays it.
    fn sound(&mut self, _sound: SoundChoice) {}

    /// These conversations were read (here or on another device): take their notifications
    /// away.
    fn close_read(&mut self, _convs: &[ConvId]) {}

    /// The app lock engaged, or another account took over: take away every message
    /// notification on screen.
    fn close_all(&mut self) {}

    /// The app lock engaged while `ringing` was on screen with the caller's name: show it
    /// again without, where a notification can be replaced.
    fn hide_caller(&mut self, _ringing: &CallNotice) {}

    /// A new version is out (the automatic check).
    fn update_available(&mut self, _version: &str) {}

    /// A call rings (with accept and decline) or stopped ringing.
    fn call(&mut self, notice: &CallNotice);

    /// Starts looping `tone`, or silences it (`None`).
    fn ring(&mut self, _tone: Option<Tone>) {}
}

/// Messages to the notifier thread.
enum Msg {
    Notice(Box<MessageNotice>, ShellStatus),
    Call(CallNotice),
    Tone(Option<CallTone>),
    /// The window is attended; drop pending notifications.
    Attended,
    /// Another account took over.
    AccountChanged,
    /// The conversations with unread messages, sorted. A conversation that left the list was
    /// read, here or on another device.
    Unread(Arc<[ConvId]>),
    /// The app lock engaged.
    Locked,
    /// The account signed out.
    SignedOut,
    /// A new version, to say so once.
    Update(String),
    /// Messages recalled, deleted or disappeared.
    Withdrawn(Vec<(ConvId, MsgId)>),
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
        let _ = self.tx.send(Msg::Notice(Box::new(notice), status.clone()));
    }

    pub fn attended(&self) {
        let _ = self.tx.send(Msg::Attended);
    }

    /// The app lock engaged: nothing shown before it stays readable.
    pub fn locked(&self) {
        let _ = self.tx.send(Msg::Locked);
    }

    /// The account signed out: nothing of it stays on screen or waits to be shown.
    pub fn signed_out(&self) {
        let _ = self.tx.send(Msg::SignedOut);
    }

    /// Says that `version` is out.
    pub fn update_available(&self, version: String) {
        let _ = self.tx.send(Msg::Update(version));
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
    fn withdrawn(&mut self, gone: &[(ConvId, MsgId)]) {
        let _ = self.tx.send(Msg::Withdrawn(gone.to_vec()));
    }

    fn call(&mut self, notice: CallNotice, _status: &ShellStatus) {
        let _ = self.tx.send(Msg::Call(notice));
    }

    fn call_tone(&mut self, tone: Option<CallTone>) {
        let _ = self.tx.send(Msg::Tone(tone));
    }

    fn account_changed(&mut self) {
        let _ = self.tx.send(Msg::AccountChanged);
    }
}

fn run(
    rx: &Receiver<Msg>,
    settings: &SharedSettings,
    mut coalescer: Coalescer,
    mut toaster: impl Toaster,
) {
    let mut unread: Arc<[ConvId]> = Arc::from([]);
    // The call notifications on screen, which name their caller.
    let mut ringing: Vec<CallNotice> = Vec::new();
    // The message each conversation's notification tells, while it may still be on screen.
    let mut on_screen: BTreeMap<ConvId, MsgId> = BTreeMap::new();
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
                if notice_wanted(settings.notifications, &status, &notice)
                    && notice_allowed(&settings, &notice, Clock::now())
                    && !silenced_by_system(&settings) =>
            {
                coalescer.push(*notice, now)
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
            Some(Msg::Locked) => {
                coalescer.clear();
                toaster.close_all();
                on_screen.clear();
                for notice in &ringing {
                    toaster.hide_caller(notice);
                }
                Vec::new()
            }
            // Nothing of an account that is gone or left stays on screen.
            Some(Msg::SignedOut | Msg::AccountChanged) => {
                coalescer.clear();
                toaster.ring(None);
                toaster.close_all();
                on_screen.clear();
                for notice in ringing.drain(..) {
                    toaster.hide_caller(&notice);
                }
                unread = Arc::default();
                Vec::new()
            }
            Some(Msg::Update(version)) => {
                if settings.notifications {
                    toaster.update_available(&version);
                }
                coalescer.poll(now)
            }
            Some(Msg::Withdrawn(gone)) => {
                for (conv, msg) in gone {
                    coalescer.withdraw(&conv, &msg);
                    if on_screen.get(&conv) == Some(&msg) {
                        on_screen.remove(&conv);
                        toaster.close_read(std::slice::from_ref(&conv));
                    }
                }
                coalescer.poll(now)
            }
            Some(Msg::Call(notice)) => {
                let id = call_id(&notice);
                if call_allowed(&settings, &notice, Clock::now()) {
                    toaster.call(&notice);
                    ringing.retain(|n| call_id(n) != id);
                    if matches!(notice, CallNotice::Incoming { .. }) {
                        ringing.push(notice);
                    }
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
        deliver(&toasts, &settings, &mut toaster, &mut on_screen);
    }
}

/// Shows `toasts` with the batch's one sound, and notes which message each notification tells.
fn deliver(
    toasts: &[Toast],
    settings: &Settings,
    toaster: &mut impl Toaster,
    on_screen: &mut BTreeMap<ConvId, MsgId>,
) {
    let sounds: Vec<SoundChoice> = toasts.iter().map(|t| sound_for(settings, t)).collect();
    let sound = batch_sound(&sounds);
    if sound != SoundChoice::Off {
        toaster.sound(sound);
    }
    for (toast, sound) in toasts.iter().zip(sounds) {
        let options = ShowOptions {
            preview: preview_for(settings, toast),
            sound,
        };
        if let Toast::Conversation { latest, .. } = toast {
            match &latest.msg {
                Some(msg) => on_screen.insert(latest.conv.clone(), msg.clone()),
                None => on_screen.remove(&latest.conv),
            };
        }
        toaster.show(toast, options);
    }
    if !toasts.is_empty() {
        toaster.attention();
    }
}

/// The one sound zalor plays for a batch. The chime goes first: where the notification server
/// plays it, zalor then adds nothing to it.
fn batch_sound(sounds: &[SoundChoice]) -> SoundChoice {
    [SoundChoice::Chime, SoundChoice::Knock]
        .into_iter()
        .find(|s| sounds.contains(s))
        .unwrap_or(SoundChoice::Off)
}

fn call_id(notice: &CallNotice) -> u32 {
    match notice {
        CallNotice::Incoming { call_id, .. } | CallNotice::Over { call_id, .. } => *call_id,
    }
}

/// The sound of `toast`: off with the sound switch, else its kind's. A summary of a burst
/// sounds as a direct message.
fn sound_for(settings: &Settings, toast: &Toast) -> SoundChoice {
    if !settings.notify_sound {
        return SoundChoice::Off;
    }
    let KindSounds {
        direct,
        groups,
        mentions,
        reactions,
        reminders,
    } = settings.desktop.sounds;
    let Toast::Conversation { latest, .. } = toast else {
        return direct;
    };
    match latest.kind {
        NoticeKind::Reaction => reactions,
        NoticeKind::Birthday | NoticeKind::Snooze | NoticeKind::CatchUp => reminders,
        NoticeKind::Message if latest.reminder => reminders,
        NoticeKind::Message if latest.mention => mentions,
        NoticeKind::Message if latest.group => groups,
        NoticeKind::Message => direct,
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

/// What the notification tests share.
#[cfg(test)]
mod testing {
    use std::time::Duration;

    use zalor_model::{ConvId, Timestamp};
    use zalor_ui::{MessageNotice, NoticeKind};

    use super::{Clock, CoalesceLimits};

    pub(super) fn notice(conv: &str, text: &str) -> MessageNotice {
        MessageNotice {
            conv: ConvId::new(conv),
            conv_name: format!("Nhóm {conv}"),
            group: conv.starts_with('g'),
            sender_name: "Lan".into(),
            sender: None,
            preview: text.into(),
            ts: Timestamp(0),
            request: false,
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

    pub(super) fn at(hour: u16, minute: u16) -> Clock {
        Clock {
            now_ms: 1_000_000,
            minute_of_day: hour * 60 + minute,
        }
    }

    pub(super) fn limits() -> CoalesceLimits {
        CoalesceLimits {
            per_conversation: Duration::from_secs(5),
            burst: 3,
            window: Duration::from_secs(10),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::testing::{limits, notice};
    use super::*;

    #[test]
    fn a_hidden_chat_is_announced_without_who_or_what() {
        let toast = Toast::Conversation {
            latest: Box::new(MessageNotice {
                private: true,
                picture: None,
                ..notice("d1", "mật khẩu là 1234")
            }),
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

    #[test]
    fn with_previews_off_no_notice_with_a_messages_words_shows_them() {
        let secret = notice("d1", "⏰ mật khẩu là 1234");
        let snooze = MessageNotice {
            kind: NoticeKind::Snooze,
            reminder: true,
            ..secret.clone()
        };
        let reminder = MessageNotice {
            reminder: true,
            ..secret.clone()
        };
        let request = MessageNotice {
            request: true,
            ..secret.clone()
        };
        for latest in [secret, snooze, reminder, request] {
            for count in [1, 3] {
                let toast = Toast::Conversation {
                    latest: Box::new(latest.clone()),
                    count,
                };
                let (title, body) = toast.content(false);
                assert!(!title.contains("1234") && !body.contains("1234"), "{body}");
            }
        }
        // Made of names, an emoji or counts, never of a message's words.
        for kind in [
            NoticeKind::Reaction,
            NoticeKind::Birthday,
            NoticeKind::CatchUp,
        ] {
            let latest = MessageNotice {
                kind,
                ..notice("d1", "made here")
            };
            let toast = Toast::Conversation {
                latest: Box::new(latest),
                count: 1,
            };
            assert_eq!(toast.content(false).1, "made here");
        }
    }

    #[test]
    fn content_respects_preview_setting() {
        let group = Toast::Conversation {
            latest: Box::new(notice("g1", "Ăn cơm chưa?")),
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
            latest: Box::new(notice("d1", "chào")),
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
            latest: Box::new(request.clone()),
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
    fn a_group_toast_names_sender_and_group_and_redacts_the_preview() {
        let toast = Toast::Conversation {
            latest: Box::new(notice("g1", "Ăn cơm chưa?")),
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
                latest: Box::new(m),
                count: 1,
            };
            assert_eq!(toast.content(false).1, "mentioned you");
            assert!(!toast.content(false).1.contains("secret"));
        });
        // 1-1: just the sender.
        let direct = Toast::Conversation {
            latest: Box::new(notice("d1", "hi")),
            count: 1,
        };
        assert_eq!(direct.content(true).0, "Lan");
    }

    #[test]
    fn a_withdrawn_message_closes_its_notification() {
        #[derive(Clone, Default)]
        struct Screen(Arc<Mutex<Vec<String>>>);
        impl Toaster for Screen {
            fn show(&mut self, toast: &Toast, _: ShowOptions) {
                self.0.lock().unwrap().push(toast.content(true).1);
            }
            fn call(&mut self, _: &CallNotice) {}
            fn close_read(&mut self, _: &[ConvId]) {
                self.0.lock().unwrap().push("closed".into());
            }
        }
        let settings = SharedSettings::new(Settings::default(), None);
        let screen = Screen::default();
        let mut notifier = Notifier::spawn(settings, limits(), screen.clone()).unwrap();
        let mut told = notice("d1", "one");
        told.msg = Some(MsgId::new("1"));
        notifier.message_arrived(told, &ShellStatus::default());
        notifier.withdrawn(&[(ConvId::new("d1"), MsgId::new("9"))]);
        notifier.withdrawn(&[(ConvId::new("d1"), MsgId::new("1"))]);
        // Taken back once only.
        notifier.withdrawn(&[(ConvId::new("d1"), MsgId::new("1"))]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while screen.0.lock().unwrap().len() < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*screen.0.lock().unwrap(), ["one", "closed"]);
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

    #[test]
    fn hidden_previews_keep_the_text_out_of_the_notification() {
        let toast = Toast::Conversation {
            latest: Box::new(notice("d1", "mật khẩu là 1234")),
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
            latest: Box::new(notice("d1", "chào")),
            count: 3,
        };
        zalor_ui::i18n::with_lang(Lang::Vi, || {
            assert_eq!(
                toast.content(false),
                ("Lan".into(), "3 tin nhắn mới".into())
            );
            let one = Toast::Conversation {
                latest: Box::new(notice("d1", "chào")),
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
        attention: Arc<Mutex<usize>>,
    }

    impl Toaster for Counter {
        fn attention(&mut self) {
            *self.attention.lock().unwrap() += 1;
        }

        fn show(&mut self, _toast: &Toast, _options: ShowOptions) {
            *self.shown.lock().unwrap() += 1;
        }

        fn sound(&mut self, _: SoundChoice) {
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
        // The muted one asked for nothing; the other for attention, once.
        wait_for(|| *counter.attention.lock().unwrap() == 1);
        assert_eq!(*counter.attention.lock().unwrap(), 1);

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

    #[test]
    fn each_kind_has_its_sound_under_the_main_switch() {
        let mut settings = Settings {
            desktop: zalor_ui::desktop_prefs::DesktopPrefs {
                sounds: KindSounds {
                    direct: SoundChoice::Chime,
                    groups: SoundChoice::Off,
                    mentions: SoundChoice::Knock,
                    reactions: SoundChoice::Off,
                    reminders: SoundChoice::Knock,
                },
                ..Default::default()
            },
            ..Settings::default()
        };
        let toast = |f: &dyn Fn(&mut MessageNotice), conv: &str| {
            let mut latest = notice(conv, "x");
            f(&mut latest);
            Toast::Conversation {
                latest: Box::new(latest),
                count: 1,
            }
        };
        let of = |s: &Settings, t: &Toast| sound_for(s, t);
        assert_eq!(of(&settings, &toast(&|_| {}, "d1")), SoundChoice::Chime);
        assert_eq!(of(&settings, &toast(&|_| {}, "g1")), SoundChoice::Off);
        assert_eq!(
            of(&settings, &toast(&|n| n.mention = true, "g1")),
            SoundChoice::Knock
        );
        assert_eq!(
            of(&settings, &toast(&|n| n.kind = NoticeKind::Reaction, "d1")),
            SoundChoice::Off
        );
        assert_eq!(
            of(&settings, &toast(&|n| n.reminder = true, "g1")),
            SoundChoice::Knock
        );
        // A snooze that is over sounds as a reminder, not as a new message.
        assert_eq!(
            of(&settings, &toast(&|n| n.kind = NoticeKind::Snooze, "d1")),
            SoundChoice::Knock
        );
        settings.notify_sound = false;
        assert_eq!(of(&settings, &toast(&|_| {}, "d1")), SoundChoice::Off);
    }

    #[test]
    fn a_batch_has_one_sound() {
        use SoundChoice::{Chime, Knock, Off};
        assert_eq!(batch_sound(&[Knock, Chime]), Chime);
        assert_eq!(batch_sound(&[Off, Knock]), Knock);
        assert_eq!(batch_sound(&[Off]), Off);
        assert_eq!(batch_sound(&[]), Off);
    }

    #[test]
    fn locking_takes_the_caller_off_a_ringing_notification() {
        #[derive(Clone, Default)]
        struct Calls(Arc<Mutex<Vec<String>>>);
        impl Toaster for Calls {
            fn show(&mut self, _: &Toast, _: ShowOptions) {}
            fn call(&mut self, notice: &CallNotice) {
                self.0
                    .lock()
                    .unwrap()
                    .push(format!("call {}", call_id(notice)));
            }
            fn hide_caller(&mut self, notice: &CallNotice) {
                self.0
                    .lock()
                    .unwrap()
                    .push(format!("hide {}", call_id(notice)));
            }
        }
        let incoming = |id| CallNotice::Incoming {
            call_id: id,
            conv: ConvId::new("c"),
            peer_name: "Lan".into(),
            video: false,
            group: false,
        };
        let calls = Calls::default();
        let settings = SharedSettings::new(Settings::default(), None);
        let mut notifier = Notifier::spawn(settings, limits(), calls.clone()).unwrap();
        let status = ShellStatus::default();
        NoticeSink::call(&mut notifier, incoming(1), &status);
        notifier.locked();
        NoticeSink::call(
            &mut notifier,
            CallNotice::Over {
                call_id: 1,
                text: String::new(),
            },
            &status,
        );
        notifier.locked();
        NoticeSink::call(&mut notifier, incoming(2), &status);
        wait_for(|| calls.0.lock().unwrap().len() == 4);
        // The call that was over when the second lock came is not shown again.
        assert_eq!(
            *calls.0.lock().unwrap(),
            ["call 1", "hide 1", "call 1", "call 2"]
        );
    }

    #[test]
    fn locking_takes_the_notifications_away() {
        #[derive(Clone, Default)]
        struct All(Arc<Mutex<usize>>);
        impl Toaster for All {
            fn show(&mut self, _: &Toast, _: ShowOptions) {}
            fn close_all(&mut self) {
                *self.0.lock().unwrap() += 1;
            }
            fn call(&mut self, _: &CallNotice) {}
        }
        let all = All::default();
        let settings = SharedSettings::new(Settings::default(), None);
        let notifier = Notifier::spawn(settings, limits(), all.clone()).unwrap();
        notifier.locked();
        wait_for(|| *all.0.lock().unwrap() == 1);
        assert_eq!(*all.0.lock().unwrap(), 1);
        notifier.signed_out();
        wait_for(|| *all.0.lock().unwrap() == 2);
    }
}
