//! [`DesktopIntegration`]: the app's [`DesktopHooks`], tying the tray, notifications and settings
//! to the UI. New-message notices reach the [`Notifier`] from the model thread instead
//! ([`zalor_ui::NoticeSink`]), so they do not depend on the window.

use std::time::{Duration, Instant};

use zalor_ui::{
    AppPrefs, BackupRequest, BackupStatus, DesktopHooks, ShellRequest, ShellSender, ShellStatus,
    UiPrefs, WindowState,
};

use crate::backup::BackupRunner;
use crate::bar_status::BarStatus;
use crate::global_keys::GlobalKeys;
use crate::notify::Notifier;
use crate::settings::SharedSettings;
use crate::startup::StartGuard;
use crate::startup::autostart;
use crate::tray::{self, Tray, TrayActions, TrayModel, TrayPresence};
use crate::update::Updates;

/// At most one window-placement write per this interval while the user drags or resizes.
const WINDOW_SAVE_INTERVAL: Duration = Duration::from_millis(750);

#[expect(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct DesktopIntegration {
    settings: SharedSettings,
    shell: ShellSender,
    notifier: Option<Notifier>,
    tray: Option<Box<dyn Tray>>,
    presence: TrayPresence,
    attended: bool,
    warned_no_tray: bool,
    /// The tray's last content, to redraw it when a setting or the language changes.
    last_model: TrayModel,
    backups: Option<BackupRunner>,
    storage: Option<crate::storage::StorageRunner>,
    speaker: crate::speech::Speaker,
    /// `--minimized`: close the window to the tray as soon as the tray is up.
    start_hidden: bool,
    /// The latest placement the window reported but has not been stored yet.
    pending_window: Option<WindowState>,
    /// When the placement was last written.
    window_saved_at: Instant,
    /// The start marker to remove once the window is up (or the app exits cleanly).
    start_guard: Option<StartGuard>,
    /// The launcher icon's unread badge (Linux), if switched on.
    badge: Option<crate::notify::dbus::Badge>,
    /// The badge count last sent.
    badge_count: Option<u32>,
    /// The conversations with unread messages last sent to the notifier.
    unread_convs: std::sync::Arc<[zalor_model::ConvId]>,
    /// The portal's colour scheme and accent, if watched.
    system: Option<crate::system::SystemWatch>,
    global_keys: Option<Box<dyn GlobalKeys>>,
    updates: Option<Updates>,
    /// The unread status for status bars, if served.
    bar: Option<BarStatus>,
    /// The app lock was on at the last status.
    locked: bool,
    signed_in: bool,
}

impl DesktopIntegration {
    pub fn new(settings: SharedSettings, shell: ShellSender, notifier: Option<Notifier>) -> Self {
        Self {
            settings,
            shell,
            notifier,
            tray: None,
            presence: TrayPresence::default(),
            attended: true,
            warned_no_tray: false,
            last_model: TrayModel::default(),
            backups: None,
            storage: None,
            speaker: crate::speech::Speaker::default(),
            start_hidden: false,
            pending_window: None,
            window_saved_at: Instant::now(),
            start_guard: None,
            badge: None,
            badge_count: None,
            unread_convs: std::sync::Arc::from([]),
            system: None,
            global_keys: None,
            updates: None,
            bar: None,
            locked: false,
            signed_in: false,
        }
    }

    /// Follows the desktop's colour scheme and accent ([`crate::system`]).
    #[must_use]
    pub fn with_system(mut self, system: crate::system::SystemWatch) -> Self {
        self.system = Some(system);
        self
    }

    /// Shows the unread count on the launcher icon (`com.canonical.Unity.LauncherEntry`).
    #[must_use]
    pub fn with_launcher_badge(mut self) -> Self {
        self.badge = crate::notify::dbus::Badge::spawn(crate::notify::DESKTOP_ENTRY);
        self
    }

    /// Publishes the unread status for status bars ([`crate::bar_status`]).
    #[must_use]
    pub fn with_bar_status(mut self, bar: BarStatus) -> Self {
        self.bar = Some(bar);
        self
    }

    /// The platform's global shortcuts ([`crate::global_keys`]).
    #[must_use]
    pub fn with_global_keys(mut self, keys: Box<dyn GlobalKeys>) -> Self {
        self.global_keys = Some(keys);
        self
    }

    /// The check for new versions ([`crate::update`]).
    #[must_use]
    pub fn with_updates(mut self, updates: Updates) -> Self {
        self.updates = Some(updates);
        self
    }

    /// Puts the global shortcuts and the automatic check where the settings say.
    fn apply_desktop_prefs(&mut self) {
        let prefs = self.settings.get().desktop;
        if let Some(keys) = &mut self.global_keys {
            keys.set(prefs.global_shortcuts);
        }
        if let Some(updates) = &self.updates {
            updates.set_auto(prefs.check_updates);
        }
    }

    /// Wires the Data & storage jobs.
    pub fn with_storage(mut self, storage: crate::storage::StorageRunner) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Wires the in-app backup jobs.
    #[must_use]
    pub fn with_backups(mut self, backups: BackupRunner) -> Self {
        self.backups = Some(backups);
        self
    }

    /// Starts with the window closed to the tray (only if a tray icon is shown).
    #[must_use]
    pub fn start_hidden(mut self, hidden: bool) -> Self {
        self.start_hidden = hidden;
        self
    }

    /// Hands over the start guard: the marker is removed once the window is up.
    #[must_use]
    pub fn with_start_guard(mut self, guard: StartGuard) -> Self {
        self.start_guard = Some(guard);
        self
    }

    /// Stores the pending placement, if any, and notes when.
    fn flush_window_state(&mut self) {
        if let Some(state) = self.pending_window.take() {
            self.settings.update(|s| s.set_window_state(state));
            self.window_saved_at = Instant::now();
        }
    }
}

impl DesktopHooks for DesktopIntegration {
    fn started(&mut self) {
        // On the main thread with the event loop running: what tray-icon needs on macOS.
        let actions = TrayActions {
            shell: self.shell.clone(),
            settings: self.settings.clone(),
        };
        self.tray = tray::start(actions, &self.presence);
        if self.tray.is_none() {
            self.presence.set(false);
        }
        // Also the main thread: hot keys are registered on it.
        self.apply_desktop_prefs();
        // Without a tray there would be no way back to a hidden window.
        if self.start_hidden && self.presence.get() {
            // The window will not paint while it starts hidden: the start itself succeeded.
            if let Some(mut guard) = self.start_guard.take() {
                guard.clear();
            }
            self.shell.send(ShellRequest::Hide);
        }
    }

    fn status_changed(&mut self, status: &ShellStatus) {
        self.last_model = TrayModel::from_status(status);
        self.last_model.show_status = self.settings.get().status_on_taskbar;
        if let Some(tray) = &mut self.tray {
            tray.update(&self.last_model);
        }
        if let Some(bar) = &mut self.bar {
            bar.update(status, self.settings.get().shows_all_previews());
        }
        if status.locked
            && !self.locked
            && let Some(notifier) = &self.notifier
        {
            notifier.locked();
        }
        self.locked = status.locked;
        if self.signed_in
            && !status.signed_in
            && let Some(notifier) = &self.notifier
        {
            notifier.signed_out();
        }
        self.signed_in = status.signed_in;
        let attended = status.attended();
        if attended
            && !self.attended
            && let Some(notifier) = &self.notifier
        {
            notifier.attended();
        }
        self.attended = attended;
        if status.unread_convs != self.unread_convs {
            self.unread_convs = status.unread_convs.clone();
            if let Some(notifier) = &self.notifier {
                notifier.unread(status.unread_convs.clone());
            }
        }
        let badge = if status.signed_in { status.unread } else { 0 };
        if self.badge_count != Some(badge) {
            self.badge_count = Some(badge);
            if let Some(b) = &self.badge {
                b.set(badge);
            }
            crate::notify::dock::set_badge(badge);
        }
    }

    fn prefs_changed(&mut self, prefs: &UiPrefs) {
        self.settings.update(|s| s.set_ui_prefs(*prefs));
    }

    fn window_state_changed(&mut self, state: &WindowState) {
        self.pending_window = Some(state.sanitized());
        if self.window_saved_at.elapsed() >= WINDOW_SAVE_INTERVAL {
            self.flush_window_state();
        }
    }

    fn window_ready(&mut self) {
        // The first frames painted: the placement is good and so is the start.
        self.flush_window_state();
        if let Some(mut guard) = self.start_guard.take() {
            guard.clear();
        }
    }

    fn app_prefs(&mut self) -> Option<AppPrefs> {
        Some(self.settings.get().app_prefs())
    }

    fn system_appearance(&mut self) -> Option<zalor_ui::SystemAppearance> {
        self.system
            .as_ref()
            .map(crate::system::SystemWatch::appearance)
    }

    fn app_prefs_changed(&mut self, prefs: &AppPrefs) {
        let before = self.settings.get();
        let now = self.settings.update(|s| s.set_app_prefs(prefs));
        if (before.autostart, before.start_minimized) != (now.autostart, now.start_minimized) {
            autostart::apply(now.autostart, now.start_minimized, self.settings.clone());
        }
        if before.store_in_keyring != now.store_in_keyring {
            zalo_client::session::set_keyring_enabled(now.store_in_keyring);
            // Moves the stored login now, off the UI thread (the keyring may prompt).
            std::thread::spawn(|| match zalo_client::session::migrate_default() {
                Ok(m) => log::info!("login storage: {m:?}"),
                Err(e) => log::warn!("login storage: {e}"),
            });
        }
        crate::real::file_prefs::set(&now.files);
        if let Some(bar) = &mut self.bar {
            bar.set_names(now.shows_all_previews());
        }
        if before.desktop != now.desktop {
            self.apply_desktop_prefs();
        }
        // The tray's labels and ticks follow the language and the switches.
        zalor_ui::i18n::set_language(prefs.effective_language());
        self.last_model.show_status = now.status_on_taskbar;
        if let Some(tray) = &mut self.tray {
            tray.update(&self.last_model);
        }
    }

    fn desktop_info(&mut self) -> zalor_ui::desktop_prefs::DesktopInfo {
        zalor_ui::desktop_prefs::DesktopInfo {
            update: self.updates.as_ref().map(Updates::status),
            shortcuts: self.global_keys.as_ref().map(|k| k.status()),
        }
    }

    fn check_for_updates(&mut self) {
        if let Some(updates) = &self.updates {
            updates.check();
        }
    }

    fn backup_request(&mut self, request: BackupRequest, account: Option<String>) {
        match &self.backups {
            Some(backups) => backups.start_for(request, account),
            None => log::warn!("no backup runner: {request:?}"),
        }
    }

    fn notifies_on_this_day(&self) -> bool {
        true
    }

    fn on_this_day(&mut self, _count: usize, busy: bool) -> bool {
        let settings = self.settings.get();
        let allowed =
            crate::notify::rules::on_this_day_allowed(&settings, busy, crate::notify::Clock::now())
                && !crate::notify::rules::silenced_by_system(&settings);
        if allowed {
            crate::notify::on_this_day();
        }
        allowed
    }

    fn storage_request(&mut self, request: zalor_ui::StorageRequest) {
        match &self.storage {
            Some(storage) => storage.start(request),
            None => log::warn!("no storage runner: {request:?}"),
        }
    }

    fn speak(&mut self, text: Option<String>) {
        self.speaker.speak(text.as_deref());
    }

    fn speech(&mut self) -> zalor_ui::Speech {
        self.speaker.status()
    }

    fn forget_account(&mut self, uid: &str) {
        if let Some(storage) = &self.storage {
            storage.forget_account(uid);
        }
    }

    fn storage_status(&mut self) -> zalor_ui::StorageStatus {
        self.storage
            .as_ref()
            .map(crate::storage::StorageRunner::status)
            .unwrap_or_default()
    }

    fn backup_status(&mut self) -> BackupStatus {
        self.backups
            .as_ref()
            .map(BackupRunner::status)
            .unwrap_or_default()
    }

    fn close_to_tray(&mut self) -> bool {
        if !self.settings.get().close_to_tray {
            return false;
        }
        if self.presence.get() {
            return true;
        }
        if !self.warned_no_tray {
            self.warned_no_tray = true;
            log::info!("close-to-tray is on, but no tray icon is shown; quitting instead");
        }
        false
    }

    fn exiting(&mut self) {
        self.flush_window_state();
        if let Some(mut guard) = self.start_guard.take() {
            guard.clear();
        }
        if let Some(tray) = &mut self.tray {
            tray.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use zalor_ui::{Waker, shell_channel};

    use super::*;
    use crate::settings::Settings;

    #[test]
    fn close_to_tray_needs_a_tray() {
        let (shell, _rx) = shell_channel(&Waker::new());
        let settings = SharedSettings::new(Settings::default(), None);
        let mut desktop = DesktopIntegration::new(settings.clone(), shell, None);
        // No tray started.
        assert!(!desktop.close_to_tray());
        desktop.presence.set(true);
        assert!(desktop.close_to_tray());
        settings.update(|s| s.close_to_tray = false);
        assert!(!desktop.close_to_tray());
    }

    #[test]
    fn global_shortcuts_follow_the_setting_and_are_off_at_first() {
        use std::sync::{Arc, Mutex};

        use zalor_ui::desktop_prefs::ShortcutStatus;

        struct Fake(Arc<Mutex<Vec<bool>>>);
        impl GlobalKeys for Fake {
            fn set(&mut self, on: bool) {
                self.0.lock().unwrap().push(on);
            }
            fn status(&self) -> ShortcutStatus {
                ShortcutStatus::Off
            }
        }
        let set = Arc::new(Mutex::new(Vec::new()));
        let (shell, _rx) = shell_channel(&Waker::new());
        let settings = SharedSettings::new(Settings::default(), None);
        let mut desktop = DesktopIntegration::new(settings.clone(), shell, None)
            .with_global_keys(Box::new(Fake(set.clone())));
        desktop.apply_desktop_prefs();
        let mut prefs = settings.get().app_prefs();
        prefs.desktop.global_shortcuts = true;
        desktop.app_prefs_changed(&prefs);
        assert_eq!(*set.lock().unwrap(), [false, true]);
        let info = desktop.desktop_info();
        assert_eq!(info.shortcuts, Some(ShortcutStatus::Off));
        assert_eq!(info.update, None);
    }

    /// Closed, so a burst becomes one notification and one "N new messages".
    fn assert_coalesces(burst: &[(zalor_ui::MessageNotice, ShellStatus)]) {
        use std::time::{Duration, Instant};

        use crate::notify::{CoalesceLimits, Coalescer, Toast, should_notify};

        let settings = Settings::default();
        let mut coalescer = Coalescer::new(CoalesceLimits::default());
        let t0 = Instant::now();
        let mut toasts = Vec::new();
        for (notice, status) in burst {
            assert!(should_notify(&settings, status, &notice.conv));
            toasts.extend(coalescer.push(notice.clone(), t0));
        }
        toasts.extend(coalescer.poll(t0 + Duration::from_secs(5)));
        assert_eq!(toasts.len(), 2);
        assert!(matches!(&toasts[1], Toast::Conversation { count, .. } if *count == 2));
    }

    /// With no UI at all (the window closed to the tray), the model thread applies the fake
    /// backend's group pings: unread counts grow, notices carry resolved names and a status that
    /// says nobody is looking, and a burst becomes coalesced notifications. Pings into the open
    /// conversation also count as unread and notify while the window is closed.
    #[test]
    fn pings_become_notifications_while_closed() {
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        use std::collections::HashSet;
        use zalor_model::{Command, ConvId, MsgId};
        use zalor_ui::{
            MessageNotice, ModelOptions, ModelThread, NoticeSink, SharedModel, event_channel,
        };

        use crate::backend::ClientThread;
        use zalor_fake::{FakeBackend, FakeScript};

        type Seen = Arc<Mutex<Vec<(MessageNotice, ShellStatus)>>>;
        struct Record(Seen);
        impl NoticeSink for Record {
            fn message_arrived(&mut self, notice: MessageNotice, status: &ShellStatus) {
                self.0.lock().unwrap().push((notice, status.clone()));
            }
        }

        let ms = Duration::from_millis;
        let script = FakeScript {
            expire_first_qr: false,
            qr_lifetime: Duration::from_mins(1),
            scan_after: ms(5),
            confirm_after: ms(5),
            history_delay: ms(5),
            ack_after: ms(5),
            reply_after: ms(5),
            ping_every: ms(30),
            ..FakeScript::default()
        };
        let (sink, events) = event_channel();
        let (client, commands) = ClientThread::spawn(FakeBackend::new(script), sink).unwrap();
        let model = SharedModel::new(Box::new(commands), &ModelOptions::default());
        let seen = Seen::default();
        let thread = ModelThread::spawn(
            model.clone(),
            events,
            Waker::new(),
            Some(Box::new(Record(seen.clone()))),
        )
        .unwrap();
        let wait_until = |done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "no pings from the fake backend");
                std::thread::sleep(ms(5));
            }
        };
        wait_until(&|| seen.lock().unwrap().len() >= 3);

        {
            let seen = seen.lock().unwrap();
            let (first, status) = &seen[0];
            assert_eq!(first.conv.as_str(), "nhom-gia-dinh");
            assert_eq!(first.conv_name, "Nhóm Gia Đình");
            assert!(first.group);
            assert_eq!(first.sender_name, "Mẹ");
            assert!(first.preview.starts_with("Tin nhắn mới số 1"));
            assert!(!status.attended());
            // The fake starts with 2 + 5 unread; each ping in the group adds one.
            // A notice's status is that of its batch, which may hold later pings too.
            assert!(status.unread >= 8);
            assert!(seen[1].1.unread >= 9);

            assert_coalesces(&seen[..3]);
        }

        // The group was open when the window closed: its pings still count and notify.
        let group = ConvId::new("nhom-gia-dinh");
        // Opening reads what is there. A notice can reach the sink after its message was
        // applied, so what came later is told by the messages, not by the number of notices.
        let read: HashSet<MsgId> = {
            let mut core = model.lock();
            let open = core.state_mut().open_conversation(&group);
            core.dispatch_all(open);
            core.set_presence(false, false);
            let window = core.state().messages(&group).expect("the group's messages");
            window.iter().filter_map(|m| m.server_id.clone()).collect()
        };
        let later = || -> Vec<(MessageNotice, ShellStatus)> {
            let seen = seen.lock().unwrap();
            seen.iter()
                .filter(|(n, _)| {
                    n.conv == group && n.msg.as_ref().is_some_and(|m| !read.contains(m))
                })
                .cloned()
                .collect()
        };
        wait_until(&|| later().len() >= 2);
        {
            let later = later();
            let core = model.lock();
            assert_eq!(core.state().active(), Some(&group));
            let unread = core.state().conversation(&group).unwrap().unread;
            assert!(
                unread as usize >= later.len(),
                "{unread} of {}",
                later.len()
            );
            assert!(later.iter().all(|(_, status)| !status.attended()));
        }

        model.lock().dispatch(Command::Shutdown);
        assert!(client.join(Duration::from_secs(5)));
        assert!(thread.join(Duration::from_secs(5)));
    }
}
