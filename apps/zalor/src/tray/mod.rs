//! The system tray icon: Show/Hide, the unread count, preference toggles and Quit.
//!
//! - Linux: `ksni` (`StatusNotifierItem` over zbus, no GTK). KDE, Xfce, Cinnamon, most tiling
//!   bars and GNOME with the `AppIndicator` extension show it. Without a `StatusNotifierWatcher` (plain
//!   GNOME, or a panel that is not up yet) the app runs without an icon until one appears;
//!   close-to-tray is off meanwhile, so the window cannot be lost. A watcher with no host counts
//!   as none, and a window already hidden is shown again when the last one goes. On an X11 session
//!   with no such host, the icon goes into the `XEmbed` system tray instead (i3bar, Polybar,
//!   stalonetray), with a menu zalor draws itself; never both.
//! - Windows and macOS: `tray-icon`, created on the main thread once the event loop runs (macOS
//!   requires that), with menu events forwarded from its global handler.
//!
//! The menu and icon contents ([`TrayModel`], [`icon_rgba_status`]) are plain functions shared by both.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use zalor_model::ConvId;
use zalor_ui::i18n::{t, tf};
use zalor_ui::{ShellRequest, ShellSender, ShellStatus, UnreadConv};

use crate::settings::SharedSettings;

/// What the tray shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the window and account"
)]
pub struct TrayModel {
    pub signed_in: bool,
    pub unread: u32,
    pub visible: bool,
    /// The most recent unread conversations (at most five), listed in the menu.
    pub top_unread: Vec<UnreadConv>,
    /// The account is in busy mode.
    pub busy: bool,
    /// The "online/busy status on the taskbar" setting.
    pub show_status: bool,
}

impl TrayModel {
    pub fn from_status(status: &ShellStatus) -> Self {
        Self {
            signed_in: status.signed_in,
            unread: status.unread,
            visible: status.visible,
            // Locked: no conversation names in the menu (the count stays).
            top_unread: if status.locked {
                Vec::new()
            } else {
                status.top_unread.to_vec()
            },
            busy: status.busy,
            show_status: false,
        }
    }

    pub fn toggle_label(&self) -> &'static str {
        if self.visible {
            t("tray.hide")
        } else {
            t("tray.show")
        }
    }

    pub fn unread_label(&self) -> String {
        match (self.signed_in, self.unread) {
            (false, _) => t("tray.not_signed_in").to_owned(),
            (true, 0) => t("tray.no_unread").to_owned(),
            (true, 1) => t("tray.one_unread").to_owned(),
            (true, n) => tf("tray.n_unread", &[("n", &n.to_string())]),
        }
    }

    /// The menu line of an unread conversation: its name and unread count.
    pub fn unread_item_label(item: &UnreadConv) -> String {
        format!("{} ({})", item.name, item.count)
    }

    /// The number on the icon; none while signed out.
    pub fn badge(&self) -> u32 {
        if self.signed_in { self.unread } else { 0 }
    }

    pub fn tooltip(&self) -> String {
        if self.signed_in && self.unread > 0 {
            format!("zalor: {}", self.unread_label())
        } else {
            "zalor".to_owned()
        }
    }
}

impl TrayModel {
    /// The icon's online (`Some(false)`) or busy (`Some(true)`) dot, when the setting asks.
    pub fn busy_dot(&self) -> Option<bool> {
        (self.show_status && self.signed_in).then_some(self.busy)
    }
}

/// A "do not disturb" choice from the tray's submenu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DndChoice {
    OneHour,
    /// Until 08:00 the next time it is 08:00.
    Tomorrow,
    Off,
    /// No notifications at all until switched off.
    MuteAll,
}

/// The hour "until tomorrow" ends at.
const MORNING_MINUTE: u16 = 8 * 60;

impl DndChoice {
    /// The new `dnd_until_ms` (0 is off). `current` is the setting now, for the "Mute all"
    /// switch, which turns itself off when it is already on.
    pub fn until_ms(self, current: i64, clock: crate::notify::Clock) -> i64 {
        const MINUTE: i64 = 60_000;
        match self {
            Self::OneHour => clock.now_ms + 60 * MINUTE,
            Self::Tomorrow => {
                let now = i64::from(clock.minute_of_day);
                let mut ahead = (i64::from(MORNING_MINUTE) - now).rem_euclid(24 * 60);
                if ahead == 0 {
                    ahead = 24 * 60;
                }
                clock.now_ms + ahead * MINUTE
            }
            Self::Off => 0,
            Self::MuteAll if current == zalor_ui::mute::FOREVER => 0,
            Self::MuteAll => zalor_ui::mute::FOREVER,
        }
    }
}

/// Something the user picked in the tray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ToggleVisible,
    /// Open this unread conversation.
    OpenConversation(ConvId),
    Dnd(DndChoice),
    ToggleCloseToTray,
    ToggleNotifications,
    TogglePreview,
    ToggleSound,
    Quit,
}

/// The menu ids of the Windows and macOS entries made on the fly.
#[cfg(any(target_os = "windows", target_os = "macos", test))]
pub mod ids {
    use super::{DndChoice, TrayAction};
    use zalor_model::ConvId;

    pub const DND_1H: &str = "dnd_1h";
    pub const DND_TOMORROW: &str = "dnd_tomorrow";
    pub const DND_OFF: &str = "dnd_off";
    pub const MUTE_ALL: &str = "mute_all";
    pub const UNREAD: &str = "unread:";

    pub fn action(id: &str) -> Option<TrayAction> {
        Some(match id {
            DND_1H => TrayAction::Dnd(DndChoice::OneHour),
            DND_TOMORROW => TrayAction::Dnd(DndChoice::Tomorrow),
            DND_OFF => TrayAction::Dnd(DndChoice::Off),
            MUTE_ALL => TrayAction::Dnd(DndChoice::MuteAll),
            _ => TrayAction::OpenConversation(ConvId::new(id.strip_prefix(UNREAD)?)),
        })
    }
}

/// Carries out tray actions. Shared with the tray's own thread or event handler.
#[derive(Clone)]
pub struct TrayActions {
    pub shell: ShellSender,
    pub settings: SharedSettings,
}

impl TrayActions {
    pub fn run(&self, action: TrayAction) {
        match action {
            TrayAction::OpenConversation(conv) => {
                self.shell.send(ShellRequest::OpenConversation(conv));
            }
            TrayAction::Dnd(choice) => {
                let clock = crate::notify::Clock::now();
                self.settings
                    .update(|s| s.dnd_until_ms = choice.until_ms(s.dnd_until_ms, clock));
            }
            TrayAction::ToggleVisible => {
                self.shell.send(ShellRequest::ToggleVisible);
            }
            TrayAction::Quit => {
                self.shell.send(ShellRequest::Quit);
            }
            TrayAction::ToggleCloseToTray => {
                self.settings.update(|s| s.close_to_tray = !s.close_to_tray);
            }
            TrayAction::ToggleNotifications => {
                self.settings.update(|s| s.notifications = !s.notifications);
            }
            TrayAction::TogglePreview => {
                self.settings.update(|s| s.show_preview = !s.show_preview);
            }
            TrayAction::ToggleSound => {
                self.settings.update(|s| s.notify_sound = !s.notify_sound);
            }
        }
    }
}

/// A running tray icon.
pub trait Tray {
    fn update(&mut self, model: &TrayModel);
    fn shutdown(&mut self) {}
}

/// Whether a tray host is showing the icon right now.
#[derive(Clone, Debug, Default)]
pub struct TrayPresence(Arc<AtomicBool>);

impl TrayPresence {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn set(&self, shown: bool) {
        self.0.store(shown, Ordering::Relaxed);
        zalor_ui::desktop_facts::set_tray_shown(shown);
    }
}

/// Starts the platform tray. Returns `None` (after logging why) when there cannot be one.
/// `presence` says whether a host shows the icon now: on Linux one may come later.
pub fn start(actions: TrayActions, presence: &TrayPresence) -> Option<Box<dyn Tray>> {
    platform::start(actions, presence)
}

/// Zalo blue.
const BLUE: [u8; 4] = [0x00, 0x68, 0xff, 0xff];
const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
const RED: [u8; 4] = [0xe5, 0x39, 0x35, 0xff];
const GREEN: [u8; 4] = [0x2e, 0xb8, 0x4b, 0xff];

#[cfg(test)]
pub fn icon_rgba(size: u32, unread: u32) -> Vec<u8> {
    icon_rgba_status(size, unread, None)
}

/// The digits (and "+") of the badge, three by five pixels, one row a byte.
const GLYPHS: [[u8; 5]; 11] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b000, 0b010, 0b111, 0b010, 0b000],
];

/// Whether `(x, y)`, in glyph pixels from the top left of the count, is lit: the number of
/// unread, "9+" from ten on.
fn count_pixel(unread: u32, x: f64, y: f64) -> bool {
    let glyphs: &[usize] = match unread {
        0 => &[],
        1..=9 => &[unread as usize],
        _ => &[9, 10],
    };
    if x < 0.0 || y < 0.0 {
        return false;
    }
    // Truncation: the positions are small and positive.
    #[expect(clippy::cast_sign_loss)]
    let (x, y) = (x as usize, y as usize);
    // Three lit columns and one between glyphs.
    glyphs
        .get(x / 4)
        .and_then(|g| GLYPHS.get(*g))
        .and_then(|rows| rows.get(y))
        .is_some_and(|row| x % 4 < 3 && row & (0b100 >> (x % 4)) != 0)
}

/// A `size`×`size` RGBA icon: a blue rounded square with a white "Z" and, with unread messages,
/// a red badge with their number in the top right corner (too small to read below 24 pixels: a
/// plain dot there). It can also carry the online (green) or busy (red) dot in the bottom right
/// corner.
pub fn icon_rgba_status(size: u32, unread: u32, busy_dot: Option<bool>) -> Vec<u8> {
    icon_with_count_from(24, size, unread, busy_dot)
}

/// [`icon_rgba_status`] with the number from `smallest` pixels on. The old X11 trays draw the
/// icon at its real size, mostly below 24 pixels, so they ask for a smaller one.
fn icon_with_count_from(smallest: u32, size: u32, unread: u32, busy_dot: Option<bool>) -> Vec<u8> {
    let s = f64::from(size);
    let radius = s * 0.22;
    let stroke = (s * 0.12).max(1.0);
    let (lo, hi) = (s * 0.28, s * 0.72);
    let dot_c = (s * 0.80, s * 0.20);
    let dot_r = s * 0.20;
    // The count needs a larger badge and whole pixels per glyph pixel.
    let cell = (size / 16).max(1);
    let numbered = unread > 0 && size >= smallest;
    let badge_r = if numbered { s * 0.32 } else { dot_r };
    let badge_c = if numbered {
        (s - badge_r, badge_r)
    } else {
        dot_c
    };
    let columns = if unread > 9 { 7 } else { 3 };
    let cell = f64::from(cell);
    let count_at = (
        (badge_c.0 - f64::from(columns) * cell / 2.0).round(),
        (badge_c.1 - 5.0 * cell / 2.0).round(),
    );

    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let inside = {
                // Rounded square: distance from the inner rectangle.
                let dx = (radius - px).max(px - (s - radius)).max(0.0);
                let dy = (radius - py).max(py - (s - radius)).max(0.0);
                dx * dx + dy * dy <= radius * radius
            };
            let z = {
                let top = (py - lo).abs() <= stroke / 2.0 && (lo..=hi).contains(&px);
                let bottom = (py - hi).abs() <= stroke / 2.0 && (lo..=hi).contains(&px);
                // The diagonal from (hi, lo) to (lo, hi): x + y = lo + hi.
                let diag = ((px + py) - (lo + hi)).abs() / std::f64::consts::SQRT_2 <= stroke / 2.0
                    && (lo..=hi).contains(&py);
                top || bottom || diag
            };
            let in_count =
                numbered && count_pixel(unread, (px - count_at.0) / cell, (py - count_at.1) / cell);
            let in_badge = unread > 0 && {
                let (dx, dy) = (px - badge_c.0, py - badge_c.1);
                dx * dx + dy * dy <= badge_r * badge_r
            };
            let dot = busy_dot.filter(|_| {
                let (dx, dy) = (px - dot_c.0, py - (s - dot_c.1));
                dx * dx + dy * dy <= dot_r * dot_r
            });
            let pixel = if let Some(busy) = dot {
                if busy { RED } else { GREEN }
            } else if in_count {
                WHITE
            } else if in_badge {
                RED
            } else if inside && z {
                WHITE
            } else if inside {
                BLUE
            } else {
                [0, 0, 0, 0]
            };
            out.extend_from_slice(&pixel);
        }
    }
    out
}

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[path = "native.rs"]
mod platform;

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    use super::{Tray, TrayActions, TrayPresence};

    pub(super) fn start(_actions: TrayActions, _presence: &TrayPresence) -> Option<Box<dyn Tray>> {
        log::info!("no system tray support on this platform");
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_the_language() {
        use zalor_ui::Lang;
        let model = TrayModel {
            signed_in: true,
            unread: 3,
            visible: true,
            top_unread: Vec::new(),
            busy: false,
            show_status: false,
        };
        zalor_ui::i18n::with_lang(Lang::Vi, || {
            assert_eq!(model.toggle_label(), "Ẩn zalor");
            assert_eq!(model.unread_label(), "3 tin nhắn chưa đọc");
            assert_eq!(model.tooltip(), "zalor: 3 tin nhắn chưa đọc");
            assert_eq!(t("tray.quit"), "Thoát");
        });
        zalor_ui::i18n::with_lang(Lang::En, || {
            assert_eq!(model.unread_label(), "3 unread messages");
        });
    }

    fn clock(now_ms: i64, minute: u16) -> crate::notify::Clock {
        crate::notify::Clock {
            now_ms,
            minute_of_day: minute,
        }
    }

    #[test]
    fn do_not_disturb_durations() {
        let hour = 3_600_000;
        assert_eq!(
            DndChoice::OneHour.until_ms(0, clock(1_000, 600)),
            1_000 + hour
        );
        // 22:30: tomorrow 08:00 is 9.5 hours away.
        assert_eq!(
            DndChoice::Tomorrow.until_ms(0, clock(0, 22 * 60 + 30)),
            19 * hour / 2
        );
        // 03:00 the same day is "tomorrow morning" 5 hours later; at exactly 08:00 it is a day.
        assert_eq!(DndChoice::Tomorrow.until_ms(0, clock(0, 3 * 60)), 5 * hour);
        assert_eq!(DndChoice::Tomorrow.until_ms(0, clock(0, 8 * 60)), 24 * hour);
        assert_eq!(DndChoice::Off.until_ms(99, clock(0, 0)), 0);
        let forever = zalor_ui::mute::FOREVER;
        assert_eq!(DndChoice::MuteAll.until_ms(0, clock(0, 0)), forever);
        assert_eq!(DndChoice::MuteAll.until_ms(forever, clock(0, 0)), 0);
    }

    #[test]
    fn the_tray_menu_actions_reach_settings_and_the_window() {
        let settings = SharedSettings::new(crate::settings::Settings::default(), None);
        let (shell, rx) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        let actions = TrayActions {
            shell,
            settings: settings.clone(),
        };
        actions.run(TrayAction::Dnd(DndChoice::MuteAll));
        assert_eq!(settings.get().dnd_until_ms, zalor_ui::mute::FOREVER);
        actions.run(TrayAction::Dnd(DndChoice::MuteAll));
        assert_eq!(settings.get().dnd_until_ms, 0);
        actions.run(TrayAction::Dnd(DndChoice::OneHour));
        assert!(settings.get().dnd_until_ms > crate::notify::Clock::now().now_ms);
        actions.run(TrayAction::Dnd(DndChoice::Off));
        assert_eq!(settings.get().dnd_until_ms, 0);
        actions.run(TrayAction::OpenConversation(ConvId::new("g1")));
        assert_eq!(
            rx.try_recv().unwrap(),
            ShellRequest::OpenConversation(ConvId::new("g1"))
        );
    }

    #[test]
    fn unread_items_show_name_and_count() {
        let item = UnreadConv {
            conv: ConvId::new("g1"),
            name: "Team".into(),
            count: 4,
        };
        assert_eq!(TrayModel::unread_item_label(&item), "Team (4)");
        let status = ShellStatus {
            signed_in: true,
            unread: 4,
            top_unread: std::sync::Arc::from([item.clone()]),
            ..ShellStatus::default()
        };
        assert_eq!(TrayModel::from_status(&status).top_unread, [item]);
    }

    #[test]
    fn a_locked_app_lists_no_conversations() {
        let item = UnreadConv {
            conv: ConvId::new("g1"),
            name: "Team".to_owned(),
            count: 4,
        };
        let mut status = ShellStatus {
            signed_in: true,
            unread: 4,
            top_unread: std::sync::Arc::from([item.clone()]),
            ..ShellStatus::default()
        };
        assert_eq!(TrayModel::from_status(&status).top_unread, [item]);
        status.locked = true;
        let model = TrayModel::from_status(&status);
        assert!(model.top_unread.is_empty());
        assert_eq!(model.unread, 4);
    }

    #[test]
    fn the_sound_switch_toggles_the_setting() {
        let settings = SharedSettings::new(crate::settings::Settings::default(), None);
        let (shell, _rx) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        let actions = TrayActions {
            shell,
            settings: settings.clone(),
        };
        assert!(settings.get().notify_sound);
        actions.run(TrayAction::ToggleSound);
        assert!(!settings.get().notify_sound);
        actions.run(TrayAction::ToggleSound);
        assert!(settings.get().notify_sound);
    }

    #[test]
    fn the_status_dot_follows_the_setting_and_the_mode() {
        let mut model = TrayModel {
            signed_in: true,
            busy: true,
            ..TrayModel::default()
        };
        assert_eq!(model.busy_dot(), None);
        model.show_status = true;
        assert_eq!(model.busy_dot(), Some(true));
        let corner = |dot| pixel(&icon_rgba_status(32, 0, dot), 32, 25, 25);
        assert_eq!(corner(Some(true)), RED);
        assert_eq!(corner(Some(false)), GREEN);
        assert_eq!(corner(None), pixel(&icon_rgba(32, 0), 32, 25, 25));
        model.signed_in = false;
        assert_eq!(model.busy_dot(), None);
    }

    #[test]
    fn made_up_menu_ids_reach_their_actions() {
        assert_eq!(
            ids::action(ids::MUTE_ALL),
            Some(TrayAction::Dnd(DndChoice::MuteAll))
        );
        assert_eq!(
            ids::action("unread:123"),
            Some(TrayAction::OpenConversation(ConvId::new("123")))
        );
        assert_eq!(ids::action("quit"), None);
    }

    #[test]
    fn labels_follow_the_status() {
        let mut model = TrayModel::from_status(&ShellStatus {
            signed_in: true,
            unread: 0,
            visible: true,
            focused: true,
            active: None,
            unread_convs: std::sync::Arc::from([]),
            top_unread: std::sync::Arc::from([]),
            busy: false,
            locked: false,
        });
        assert_eq!(model.toggle_label(), "Hide zalor");
        assert_eq!(model.unread_label(), "No unread messages");
        assert_eq!(model.tooltip(), "zalor");
        model.unread = 1;
        assert_eq!(model.unread_label(), "1 unread message");
        model.unread = 12;
        model.visible = false;
        assert_eq!(model.unread_label(), "12 unread messages");
        assert_eq!(model.tooltip(), "zalor: 12 unread messages");
        assert_eq!(model.toggle_label(), "Show zalor");
        model.signed_in = false;
        assert_eq!(model.unread_label(), "Not signed in");
    }

    fn pixel(data: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        data[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn icon_has_badge_only_when_asked() {
        let size = 32;
        let plain = icon_rgba(size, 0);
        let badged = icon_rgba(size, 3);
        assert_eq!(plain.len(), (size * size * 4) as usize);
        // Corners are transparent, the middle edge is blue, the "Z" bar is white.
        assert_eq!(pixel(&plain, size, 0, 0)[3], 0);
        assert_eq!(pixel(&plain, size, 2, 16), BLUE);
        assert_eq!(pixel(&plain, size, 16, 9), WHITE);
        // The badge sits in the top right.
        assert_eq!(pixel(&badged, size, 25, 6), RED);
        assert_ne!(pixel(&plain, size, 25, 6), RED);
    }

    /// zalor started at login can be up before the panel that hosts tray icons; and once the
    /// window is closed to the tray, losing the last host must bring it back. A watcher alone
    /// shows nothing.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a private session bus: dbus-run-session"]
    fn the_icon_follows_the_tray_host() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        use zalor_ui::ShellRequest;

        struct Watcher(Arc<AtomicBool>);
        #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
        impl Watcher {
            #[expect(clippy::unused_self, reason = "a D-Bus method")]
            fn register_status_notifier_item(&self, service: &str) {
                log::debug!("{service} registered");
            }

            #[zbus(property)]
            fn is_status_notifier_host_registered(&self) -> bool {
                self.0.load(Ordering::SeqCst)
            }
        }

        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "{what}");
                std::thread::sleep(Duration::from_millis(50));
            }
        };

        // dbus-run-session makes its socket under /tmp; a user's own bus does not.
        assert!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|a| a.contains("/tmp/dbus-")),
            "refusing to run on a session bus that is not private"
        );
        let (shell, requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        let actions = TrayActions {
            shell,
            settings: SharedSettings::new(crate::settings::Settings::default(), None),
        };
        let presence = TrayPresence::default();
        // No X display: the SNI side alone, and nothing goes into the user's own X tray.
        let mut tray =
            platform::start_with(actions, &presence, None).expect("the icon waits for a host");
        assert!(!presence.get(), "nothing shows it yet");

        let has_host = Arc::new(AtomicBool::new(false));
        let watcher = zbus::blocking::connection::Builder::session()
            .and_then(|b| b.serve_at("/StatusNotifierWatcher", Watcher(has_host.clone())))
            .and_then(|b| b.name("org.kde.StatusNotifierWatcher"))
            .and_then(zbus::blocking::connection::Builder::build)
            .unwrap();
        let signal = |member: &str| {
            watcher
                .emit_signal(
                    None::<&str>,
                    "/StatusNotifierWatcher",
                    "org.kde.StatusNotifierWatcher",
                    member,
                    &(),
                )
                .unwrap();
        };
        std::thread::sleep(Duration::from_millis(500));
        assert!(!presence.get(), "a watcher without a host shows nothing");

        has_host.store(true, Ordering::SeqCst);
        signal("StatusNotifierHostRegistered");
        wait("the host came late", &|| presence.get());

        // The window is closed to the tray, then the host goes.
        tray.update(&TrayModel::default());
        has_host.store(false, Ordering::SeqCst);
        signal("StatusNotifierHostUnregistered");
        wait("the host went", &|| !presence.get());
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(10)),
            Ok(ShellRequest::Show)
        );

        // A panel that restarts at once does not bring the window up.
        has_host.store(true, Ordering::SeqCst);
        signal("StatusNotifierHostRegistered");
        wait("back", &|| presence.get());
        watcher
            .release_name("org.kde.StatusNotifierWatcher")
            .unwrap();
        wait("restarting", &|| !presence.get());
        watcher
            .request_name("org.kde.StatusNotifierWatcher")
            .unwrap();
        wait("restarted", &|| presence.get());
        assert!(requests.recv_timeout(Duration::from_secs(5)).is_err());
        tray.shutdown();
    }

    #[test]
    fn the_badge_counts_up_to_nine() {
        let size = 32;
        let white_in_badge = |unread| {
            let data = icon_rgba(size, unread);
            (0..13)
                .flat_map(|y| (19..32).map(move |x| (x, y)))
                .filter(|&(x, y)| pixel(&data, size, x, y) == WHITE)
                .count()
        };
        // Each number looks different, and everything past nine looks the same.
        let shapes: Vec<Vec<u8>> = (1..=10).map(|n| icon_rgba(size, n)).collect();
        for (i, a) in shapes.iter().enumerate() {
            assert!(shapes.iter().skip(i + 1).all(|b| a != b), "{}", i + 1);
        }
        assert_eq!(icon_rgba(size, 10), icon_rgba(size, 4000));
        assert!(white_in_badge(1) > 0 && white_in_badge(8) > white_in_badge(1));
        // Too small for digits: a dot.
        assert_eq!(icon_rgba(16, 3), icon_rgba(16, 40));
        // Unless asked for, as the X11 tray does.
        assert_ne!(
            icon_with_count_from(14, 19, 3, None),
            icon_with_count_from(14, 19, 8, None)
        );
    }
}
