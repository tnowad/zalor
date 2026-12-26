//! The real [`Toaster`]: notify-rust, the sounds and, on XDG desktops, clicks and replies.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(all(unix, not(target_os = "macos")))]
use std::time::Duration;

use zalor_model::ConvId;
use zalor_ui::desktop_prefs::SoundChoice;
use zalor_ui::i18n::{t, tf};
use zalor_ui::{CallNotice, ShellSender};

#[cfg(all(unix, not(target_os = "macos")))]
use super::dbus::Caps;
use super::sound::{Ringer, Tone};
use super::{ShowOptions, Toast, Toaster, call_content};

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
    fn insert(&mut self, conv: &ConvId, id: u32) {
        if let Some(old) = self.by_conv.insert(conv.clone(), id) {
            self.by_id.remove(&old);
        }
        // A server that was restarted counts its ids from the start again.
        if let Some(other) = self.by_id.insert(id, conv.clone())
            && other != *conv
        {
            self.by_conv.remove(&other);
        }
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
fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says that a notification's reply was refused behind the app lock. It names neither the chat
/// nor what was typed. Runs on the reply listener's thread.
#[cfg(all(unix, not(target_os = "macos")))]
fn tell_reply_refused() {
    let shown = notify_rust::Notification::new()
        .appname("zalor")
        .icon(DESKTOP_ENTRY)
        .hint(notify_rust::Hint::DesktopEntry(DESKTOP_ENTRY.into()))
        .summary(t("notify.reply_not_sent"))
        .body(t("notify.reply_locked"))
        .show();
    if let Err(e) = shown {
        log::warn!("cannot say that the reply was not sent: {e}");
    }
}

/// What waits for the clicks of each notification, by id.
#[cfg(all(unix, not(target_os = "macos")))]
type OnAction = Box<dyn FnMut(&str) + Send>;

#[cfg(all(unix, not(target_os = "macos")))]
type Waiting = Arc<Mutex<HashMap<u32, OnAction>>>;

/// Hands `action` to whoever waits for notification `id`, until the server closes it.
#[cfg(all(unix, not(target_os = "macos")))]
fn dispatch(waiting: &Waiting, id: u32, action: &str) {
    let Some(mut on_action) = lock(waiting).remove(&id) else {
        return;
    };
    // Run without the lock: it may wait for the activation token.
    on_action(action);
    if action != crate::notify::dbus::CLOSED {
        lock(waiting).entry(id).or_insert(on_action);
    }
}

/// The gallery's once-a-day note, switched on by the user. It names no chat and shows no
/// picture. Shown from its own thread: the notification server may be slow.
pub fn on_this_day() {
    let shown = std::thread::Builder::new()
        .name("zalor-on-this-day".into())
        .spawn(|| {
            let mut note = notify_rust::Notification::new();
            note.appname("zalor")
                .summary(t("gal.memories"))
                .body(t("gal.notice_body"));
            #[cfg(all(unix, not(target_os = "macos")))]
            note.icon(DESKTOP_ENTRY)
                .hint(notify_rust::Hint::DesktopEntry(DESKTOP_ENTRY.into()));
            if let Err(e) = note.show() {
                log::warn!("cannot show the notification: {e}");
            }
        });
    if let Err(e) = shown {
        log::warn!("cannot start the notification thread: {e}");
    }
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
    bus: Option<crate::notify::dbus::Bus>,
    #[cfg(all(unix, not(target_os = "macos")))]
    hears_replies: bool,
    /// The service that gave out the ids held here (XDG only).
    #[cfg(all(unix, not(target_os = "macos")))]
    server: Option<String>,
    /// The notifications whose clicks are awaited, by id (XDG only).
    #[cfg(all(unix, not(target_os = "macos")))]
    waiting: Waiting,
    /// Activation tokens of clicked notifications (XDG only), filled by the bus listener.
    #[cfg(all(unix, not(target_os = "macos")))]
    tokens: Arc<crate::notify::dbus::TokenBook>,
    /// Log a missing notification daemon once, not for every message.
    warned: bool,
    /// The notification sound, if its file could be written.
    chime: Option<crate::notify::sound::Chime>,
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
            hears_replies: false,
            #[cfg(all(unix, not(target_os = "macos")))]
            server: None,
            #[cfg(all(unix, not(target_os = "macos")))]
            tokens: Arc::default(),
            #[cfg(all(unix, not(target_os = "macos")))]
            waiting: Waiting::default(),
            warned: false,
            chime: None,
            ringer: None,
        }
    }

    /// Plays the notification sound ourselves when the server does not (the server's own is
    /// switched off in that case, so there is one sound, and none when the setting is off).
    #[must_use]
    pub fn with_chime(mut self, chime: Option<crate::notify::sound::Chime>) -> Self {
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
fn remembered_caps(known: &mut Option<Caps>, ask: impl FnOnce() -> Option<Caps>) -> Caps {
    if let Some(caps) = *known {
        return caps;
    }
    // A server that cannot be asked now is asked again next time.
    *known = ask();
    log::debug!("notification server capabilities: {known:?}");
    known.unwrap_or_else(Caps::unknown)
}

#[cfg(all(unix, not(target_os = "macos")))]
impl SystemToaster {
    /// Forgets every id when the service they came from is gone: its successor counts from the
    /// start again, and an old id could name a ringing call's notification.
    fn forget_if_restarted(&mut self) {
        let Some(now) = self.bus.as_ref().map(crate::notify::dbus::Bus::server) else {
            return;
        };
        if self.server.is_some() && self.server != now {
            *lock(&self.shown) = Shown::default();
            lock(&self.waiting).clear();
            self.calls.clear();
        }
        self.server = now;
    }

    /// What the server supports. Asked until a server answers; until then it gets the default
    /// action only.
    fn caps(&mut self) -> Caps {
        remembered_caps(&mut self.caps, crate::notify::dbus::capabilities)
    }

    /// The session bus handle. The inline-reply listener starts once the server is known to
    /// offer replies.
    fn bus(&mut self) -> Option<&crate::notify::dbus::Bus> {
        if self.bus.is_none() {
            let bus = crate::notify::dbus::Bus::session()?;
            bus.listen_tokens(Arc::clone(&self.tokens));
            let waiting = Arc::clone(&self.waiting);
            bus.listen_actions(move |id, action| dispatch(&waiting, id, action));
            self.bus = Some(bus);
        }
        if !self.hears_replies && self.caps().inline_reply {
            let (shell, shown) = (self.shell.clone(), self.shown.clone());
            self.bus.as_ref()?.listen_replies(move |id, text| {
                let text = text.trim().to_owned();
                let conv = lock(&shown).by_id.get(&id).cloned();
                if let Some(conv) = conv
                    && !text.is_empty()
                    && !shell.reply(conv, text)
                {
                    tell_reply_refused();
                }
            });
            self.hears_replies = true;
        }
        self.bus.as_ref()
    }
}

impl Toaster for SystemToaster {
    /// Sway and i3 light up the workspace, task bars the entry, with or without a notification
    /// server.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn attention(&mut self) {
        self.shell.send(zalor_ui::ShellRequest::Attention);
    }

    fn ring(&mut self, tone: Option<Tone>) {
        if let Some(ringer) = &mut self.ringer {
            ringer.set(tone);
        }
    }

    fn sound(&mut self, sound: SoundChoice) {
        // Windows and macOS: the notification carries the sound, so that Focus and Do Not
        // Disturb silence it with the notification.
        if cfg!(any(windows, target_os = "macos")) {
            return;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if sound == SoundChoice::Chime && self.caps().sound {
            // The server plays the `sound-name` hint.
            return;
        }
        if let Some(chime) = &self.chime {
            chime.play(sound);
        }
    }

    fn close_all(&mut self) {
        #[cfg(all(unix, not(target_os = "macos")))]
        self.forget_if_restarted();
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let mut ids: Vec<u32> = {
                let mut shown = lock(&self.shown);
                shown.by_conv.clear();
                shown.by_id.drain().map(|(id, _)| id).collect()
            };
            // The calls' name their callers too.
            ids.extend(std::mem::take(&mut self.calls).into_values());
            if let Some(bus) = self.bus() {
                for id in ids {
                    bus.close(id);
                }
            }
        }
    }

    fn hide_caller(&mut self, ringing: &CallNotice) {
        // Only where the notification can be replaced: elsewhere this would add a second one.
        if cfg!(all(unix, not(target_os = "macos"))) {
            self.call(ringing);
        }
    }

    fn update_available(&mut self, version: &str) {
        #[cfg(all(unix, not(target_os = "macos")))]
        self.forget_if_restarted();
        let mut n = notify_rust::Notification::new();
        n.appname("zalor")
            .summary(&tf("desktop.update_notice_title", &[("v", version)]))
            .body(t("desktop.update_notice_body"));
        #[cfg(all(unix, not(target_os = "macos")))]
        n.icon(DESKTOP_ENTRY)
            .hint(notify_rust::Hint::DesktopEntry(DESKTOP_ENTRY.into()));
        #[cfg(windows)]
        windows_app_id(&mut n);
        #[cfg(all(unix, not(target_os = "macos")))]
        let posted = self.post(&mut n, 0, &[]);
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let posted = n.show();
        if let Err(e) = posted {
            log::debug!("cannot show the update notification: {e}");
        }
    }

    fn close_read(&mut self, convs: &[ConvId]) {
        #[cfg(all(unix, not(target_os = "macos")))]
        self.forget_if_restarted();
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
        #[cfg(all(unix, not(target_os = "macos")))]
        self.forget_if_restarted();
        let (summary, body) = toast.content(options.preview);
        #[cfg(all(unix, not(target_os = "macos")))]
        let caps = self.caps();
        #[cfg(all(unix, not(target_os = "macos")))]
        let body = if caps.markup {
            escape_markup(&body)
        } else {
            body
        };
        let mut n = notify_rust::Notification::new();
        n.appname("zalor").summary(&summary).body(&body);
        #[cfg(windows)]
        windows_app_id(&mut n);
        // The notification this one replaces, and the hints `Bus::notify` cannot read back.
        #[cfg(all(unix, not(target_os = "macos")))]
        let (mut replaces, mut custom) = (0, Vec::new());
        #[cfg(any(windows, target_os = "macos"))]
        match options.sound {
            SoundChoice::Chime => {
                n.sound_name(if cfg!(windows) { "IM" } else { "Ping" });
            }
            SoundChoice::Knock => {
                n.sound_name(if cfg!(windows) { "Default" } else { "Tink" });
            }
            SoundChoice::Off => {}
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            n.icon(DESKTOP_ENTRY)
                .hint(notify_rust::Hint::DesktopEntry(DESKTOP_ENTRY.into()))
                .hint(notify_rust::Hint::Category("im.received".into()));
            if options.sound == SoundChoice::Chime && caps.sound {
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
                custom.push(("x-canonical-private-synchronous", conv.as_str().to_owned()));
                if !toast.is_request() && !toast.is_private() && toast.has_chat() && !locked {
                    if caps.actions {
                        n.action(ACTION_MARK_READ, t("notify.mark_read"));
                    }
                    if caps.inline_reply {
                        let name = toast.reply_target().unwrap_or_default();
                        n.action(ACTION_REPLY, t("notify.reply"));
                        custom.push((
                            "x-kde-reply-placeholder-text",
                            tf("notify.reply_placeholder", &[("name", name)]),
                        ));
                    }
                }
                if let Some(id) = lock(&self.shown).by_conv.get(conv) {
                    replaces = *id;
                }
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        let posted = self.post(&mut n, replaces, &custom);
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let posted = n.show();
        match posted {
            Ok(handle) => {
                self.warned = false;
                log::debug!("notification shown for {:?}", toast.conv());
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    self.watch(toast.conv().cloned(), handle);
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
        #[cfg(all(unix, not(target_os = "macos")))]
        self.forget_if_restarted();
        let (mut summary, body) = call_content(notice);
        // Behind the app lock the ringing names nobody.
        if zalor_ui::app_lock_ui::is_locked() {
            "Zalo".clone_into(&mut summary);
        }
        let mut n = notify_rust::Notification::new();
        n.appname("zalor").summary(&summary).body(&body);
        #[cfg(windows)]
        windows_app_id(&mut n);
        #[cfg(all(unix, not(target_os = "macos")))]
        let replaces;
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            n.icon("call-start")
                .hint(notify_rust::Hint::DesktopEntry(DESKTOP_ENTRY.into()))
                .hint(notify_rust::Hint::Category("im".into()));
            match notice {
                CallNotice::Incoming { call_id, .. } => {
                    replaces = self.calls.get(call_id).copied().unwrap_or(0);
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
                    replaces = id;
                    n.timeout(notify_rust::Timeout::Milliseconds(5_000));
                }
            }
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        if matches!(notice, CallNotice::Over { .. }) {
            return;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        let posted = self.post(&mut n, replaces, &[]);
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let posted = n.show();
        match posted {
            Ok(handle) => {
                log::debug!("call notification shown: {notice:?}");
                #[cfg(all(unix, not(target_os = "macos")))]
                if let CallNotice::Incoming { call_id, conv, .. } = notice {
                    // A replaced notification normally keeps its id.
                    if self.calls.insert(*call_id, handle) != Some(handle) {
                        self.watch_call(*call_id, conv.clone(), handle);
                    }
                }
                #[cfg(not(all(unix, not(target_os = "macos"))))]
                drop(handle);
            }
            Err(e) => log::warn!("cannot show the call notification: {e}"),
        }
    }
}

/// Posts as zalor when it was installed (the NSIS installer gives its Start menu shortcut this
/// id). A portable copy has no such shortcut, and Windows drops notifications of an id it does
/// not know, so it keeps notify-rust's default.
#[cfg(windows)]
fn windows_app_id(n: &mut notify_rust::Notification) {
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("uninstall.exe").is_file()))
        .unwrap_or(false);
    if installed {
        n.app_id(DESKTOP_ENTRY);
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
    fn watch_call(&mut self, call_id: u32, conv: ConvId, id: u32) {
        let shell = self.shell.clone();
        let tokens = Arc::clone(&self.tokens);
        let on_action = move |action: &str| {
            let request = match action {
                "accept" => zalor_ui::ShellRequest::AnswerCall { call_id },
                "decline" => zalor_ui::ShellRequest::DeclineCall { call_id },
                "default" => zalor_ui::ShellRequest::OpenConversation(conv.clone()),
                _ => return,
            };
            let token = match request {
                zalor_ui::ShellRequest::DeclineCall { .. } => None,
                _ => tokens.take_wait(id, TOKEN_WAIT),
            };
            shell.send_activated(token, request);
        };
        lock(&self.waiting).insert(id, Box::new(on_action));
    }

    /// Sends `n` on the connection that listens for its clicks, and returns its id.
    fn post(
        &mut self,
        n: &mut notify_rust::Notification,
        replaces: u32,
        custom: &[(&str, String)],
    ) -> Result<u32, String> {
        if let Some(bus) = self.bus() {
            let id = bus.notify(n, replaces, custom)?;
            // Asked after: the call may have started the service.
            self.server = bus.clone().server();
            return Ok(id);
        }
        // Without it (not Linux, no session bus) there are no clicks to hear.
        if replaces != 0 {
            n.id(replaces);
        }
        n.show().map(|h| h.id()).map_err(|e| e.to_string())
    }

    /// Waits for a click or button. A replaced notification keeps its id, so what already
    /// waits for that id covers the new content too; when the notification is closed it is
    /// forgotten, so the next one for the conversation gets a new waiter.
    fn watch(&mut self, conv: Option<ConvId>, id: u32) {
        if let Some(conv) = &conv {
            let mut shown = lock(&self.shown);
            if shown.by_conv.get(conv) == Some(&id) {
                return;
            }
            shown.insert(conv, id);
        }
        let shell = self.shell.clone();
        let shown = self.shown.clone();
        let tokens = Arc::clone(&self.tokens);
        let on_action = move |action: &str| {
            let request = match (action, conv.clone()) {
                (crate::notify::dbus::CLOSED, _) => {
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
        };
        lock(&self.waiting).insert(id, Box::new(on_action));
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "toaster_bus_tests.rs"]
mod bus_tests;

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use zalor_model::ConvId;

    use super::*;
    use crate::notify::testing::notice;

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
        shown.insert(&a, 7);
        shown.insert(&b, 8);
        assert_eq!(
            shown.by_id.get(&7),
            Some(&a),
            "a reply finds its conversation"
        );
        // A replaced notification may get a new id: the old one is forgotten.
        shown.insert(&a, 9);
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
        let toast = Toast::Conversation {
            latest: Box::new(latest),
            count: 1,
        };
        let options = ShowOptions {
            preview: true,
            sound: SoundChoice::Off,
        };
        toaster.show(&toast, options);
        thread::sleep(Duration::from_secs(3));
        // The same conversation again replaces it.
        toaster.show(&toast, options);
        thread::sleep(Duration::from_secs(3));
        toaster.close_read(&[ConvId::new("g1")]);
        thread::sleep(Duration::from_secs(1));
    }

    /// zalor can start before the notification server (at login): what could not be asked then
    /// is asked again, or replies, buttons and markup escaping would stay off for good.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn capabilities_are_asked_again_until_a_server_answers() {
        let server = Caps {
            actions: true,
            inline_reply: true,
            sound: true,
            markup: true,
        };
        let mut known = None;
        assert_eq!(remembered_caps(&mut known, || None), Caps::unknown());
        assert_eq!(remembered_caps(&mut known, || Some(server)), server);
        assert_eq!(remembered_caps(&mut known, || None), server);
    }
}
