//! The system tray icon: Show/Hide, the unread count, preference toggles and Quit.
//!
//! - Linux: `ksni` (`StatusNotifierItem` over zbus, no GTK). KDE, Xfce, Cinnamon, most tiling
//!   bars and GNOME with the `AppIndicator` extension show it. Without a `StatusNotifierWatcher` (plain
//!   GNOME), starting it fails and the app runs without a tray; close-to-tray is then off, so the
//!   window cannot be lost.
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
    }
}

/// Starts the platform tray. Returns `None` (after logging why) when there is no tray host.
pub fn start(actions: TrayActions, presence: &TrayPresence) -> Option<Box<dyn Tray>> {
    let tray = platform::start(actions, presence);
    presence.set(tray.is_some());
    tray
}

/// Zalo blue.
const BLUE: [u8; 4] = [0x00, 0x68, 0xff, 0xff];
const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
const RED: [u8; 4] = [0xe5, 0x39, 0x35, 0xff];
const GREEN: [u8; 4] = [0x2e, 0xb8, 0x4b, 0xff];

#[cfg(test)]
pub fn icon_rgba(size: u32, badge: bool) -> Vec<u8> {
    icon_rgba_status(size, badge, None)
}

/// A `size`×`size` RGBA icon: a blue rounded square with a white "Z", and a red dot in the top
/// right corner when `badge` is set.
/// It can also carry the online (green) or busy (red) dot in the bottom right corner.
pub fn icon_rgba_status(size: u32, badge: bool, busy_dot: Option<bool>) -> Vec<u8> {
    let s = f64::from(size);
    let radius = s * 0.22;
    let stroke = (s * 0.12).max(1.0);
    let (lo, hi) = (s * 0.28, s * 0.72);
    let badge_c = (s * 0.80, s * 0.20);
    let badge_r = s * 0.20;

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
            let in_badge = badge && {
                let (dx, dy) = (px - badge_c.0, py - badge_c.1);
                dx * dx + dy * dy <= badge_r * badge_r
            };
            let dot = busy_dot.filter(|_| {
                let (dx, dy) = (px - badge_c.0, py - (s - badge_c.1));
                dx * dx + dy * dy <= badge_r * badge_r
            });
            let pixel = if let Some(busy) = dot {
                if busy { RED } else { GREEN }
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
mod platform {
    //! ksni on its own thread; updates go through a channel so the UI thread never waits on
    //! D-Bus.

    use std::sync::mpsc::{self, Sender};
    use std::thread;

    use ksni::blocking::TrayMethods;
    use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
    use ksni::{MenuItem, OfflineReason, ToolTip};

    use super::{
        DndChoice, Tray, TrayAction, TrayActions, TrayModel, TrayPresence, icon_rgba_status, t,
    };

    struct Sni {
        model: TrayModel,
        actions: TrayActions,
        presence: TrayPresence,
    }

    fn argb(size: u32, badge: bool, busy_dot: Option<bool>) -> ksni::Icon {
        let mut data = icon_rgba_status(size, badge, busy_dot);
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.rotate_right(1); // RGBA -> ARGB, network byte order
        }
        ksni::Icon {
            width: size.cast_signed(),
            height: size.cast_signed(),
            data,
        }
    }

    fn item(label: impl Into<String>, action: TrayAction) -> MenuItem<Sni> {
        StandardItem {
            label: label.into(),
            activate: Box::new(move |t: &mut Sni| t.actions.run(action.clone())),
            ..Default::default()
        }
        .into()
    }

    fn check(label: &str, checked: bool, action: TrayAction) -> MenuItem<Sni> {
        CheckmarkItem {
            label: label.into(),
            checked,
            activate: Box::new(move |t: &mut Sni| t.actions.run(action.clone())),
            ..Default::default()
        }
        .into()
    }

    /// The "Do not disturb" submenu and the "Mute all" switch.
    fn dnd_items(until_ms: i64) -> Vec<MenuItem<Sni>> {
        let now = crate::notify::Clock::now().now_ms;
        let muted_all = until_ms == zalor_ui::mute::FOREVER;
        let timed = !muted_all && until_ms > now;
        let label = if timed {
            format!("{} \u{2022}", t("tray.dnd"))
        } else {
            t("tray.dnd").to_owned()
        };
        vec![
            SubMenu {
                label,
                submenu: vec![
                    item(t("tray.dnd_1h"), TrayAction::Dnd(DndChoice::OneHour)),
                    item(t("tray.dnd_tomorrow"), TrayAction::Dnd(DndChoice::Tomorrow)),
                    item(t("tray.dnd_off"), TrayAction::Dnd(DndChoice::Off)),
                ],
                ..Default::default()
            }
            .into(),
            check(
                t("tray.mute_all"),
                muted_all,
                TrayAction::Dnd(DndChoice::MuteAll),
            ),
        ]
    }

    impl ksni::Tray for Sni {
        fn id(&self) -> String {
            "zalor".into()
        }

        fn title(&self) -> String {
            "zalor".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let badge = self.model.signed_in && self.model.unread > 0;
            [22, 32, 48, 64]
                .into_iter()
                .map(|s| argb(s, badge, self.model.busy_dot()))
                .collect()
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip {
                title: self.model.tooltip(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.actions.run(TrayAction::ToggleVisible);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let settings = self.actions.settings.get();
            let mut menu = vec![
                item(self.model.toggle_label(), TrayAction::ToggleVisible),
                StandardItem {
                    label: self.model.unread_label(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            ];
            if self.model.signed_in {
                for unread in &self.model.top_unread {
                    menu.push(item(
                        TrayModel::unread_item_label(unread),
                        TrayAction::OpenConversation(unread.conv.clone()),
                    ));
                }
            }
            menu.push(MenuItem::Separator);
            menu.extend(dnd_items(settings.dnd_until_ms));
            menu.extend([
                check(
                    t("tray.close_to_tray"),
                    settings.close_to_tray,
                    TrayAction::ToggleCloseToTray,
                ),
                check(
                    t("tray.notifications"),
                    settings.notifications,
                    TrayAction::ToggleNotifications,
                ),
                check(
                    t("tray.preview"),
                    settings.show_preview,
                    TrayAction::TogglePreview,
                ),
                check(
                    t("tray.sound"),
                    settings.notify_sound,
                    TrayAction::ToggleSound,
                ),
                MenuItem::Separator,
                item(t("tray.quit"), TrayAction::Quit),
            ]);
            menu
        }

        fn watcher_online(&self) {
            log::info!("tray host is back");
            self.presence.set(true);
        }

        fn watcher_offline(&self, reason: OfflineReason) -> bool {
            log::warn!("tray host went away ({reason:?}); close-to-tray is off until it returns");
            self.presence.set(false);
            true
        }
    }

    enum Update {
        Model(TrayModel),
        Shutdown,
    }

    struct KsniTray {
        tx: Sender<Update>,
    }

    impl Tray for KsniTray {
        fn update(&mut self, model: &TrayModel) {
            let _ = self.tx.send(Update::Model(model.clone()));
        }

        fn shutdown(&mut self) {
            let _ = self.tx.send(Update::Shutdown);
        }
    }

    pub(super) fn start(actions: TrayActions, presence: &TrayPresence) -> Option<Box<dyn Tray>> {
        let sni = Sni {
            model: TrayModel::default(),
            actions,
            presence: presence.clone(),
        };
        let handle = match sni.spawn() {
            Ok(handle) => handle,
            Err(e) => {
                log::warn!(
                    "no system tray ({e}); on GNOME, install the AppIndicator extension. \
                     Running without a tray icon."
                );
                return None;
            }
        };
        let (tx, rx) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("zalor-tray".into())
            .spawn(move || {
                for update in rx {
                    match update {
                        Update::Model(model) => {
                            if handle.update(|t: &mut Sni| t.model = model).is_none() {
                                return;
                            }
                        }
                        Update::Shutdown => {
                            handle.shutdown().wait();
                            return;
                        }
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("cannot start the tray update thread: {e}");
            return None;
        }
        log::info!("tray icon registered (StatusNotifierItem)");
        Some(Box::new(KsniTray { tx }))
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod platform {
    //! tray-icon, living on the main (UI) thread.

    use std::sync::Arc;

    use tray_icon::menu::{
        CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
    };
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::{Tray, TrayAction, TrayActions, TrayModel, TrayPresence, icon_rgba_status, ids, t};
    use crate::settings::SharedSettings;

    const ICON_SIZE: u32 = 32;

    const DND_KEYS: [&str; 3] = ["tray.dnd_1h", "tray.dnd_tomorrow", "tray.dnd_off"];

    struct NativeTray {
        icon: TrayIcon,
        menu: Menu,
        /// The unread conversations listed under the count, and their menu entries.
        listed: Vec<zalor_ui::UnreadConv>,
        entries: Vec<MenuItem>,
        dnd: Submenu,
        dnd_choices: [MenuItem; 3],
        mute_all: CheckMenuItem,
        toggle: MenuItem,
        unread: MenuItem,
        close: CheckMenuItem,
        notify: CheckMenuItem,
        preview: CheckMenuItem,
        sound: CheckMenuItem,
        quit: MenuItem,
        settings: SharedSettings,
        badge: bool,
        busy_dot: Option<bool>,
    }

    /// Where the unread conversations go: after "show/hide" and the unread count.
    const UNREAD_AT: usize = 2;

    impl NativeTray {
        fn list_unread(&mut self, unread: &[zalor_ui::UnreadConv]) {
            if unread == self.listed {
                return;
            }
            for entry in self.entries.drain(..) {
                if let Err(e) = self.menu.remove(&entry) {
                    log::debug!("cannot remove a tray entry: {e}");
                }
            }
            for (i, item) in unread.iter().enumerate() {
                let entry = MenuItem::with_id(
                    format!("{}{}", ids::UNREAD, item.conv.as_str()),
                    TrayModel::unread_item_label(item),
                    true,
                    None,
                );
                match self.menu.insert(&entry, UNREAD_AT + i) {
                    Ok(()) => self.entries.push(entry),
                    Err(e) => log::debug!("cannot add a tray entry: {e}"),
                }
            }
            self.listed = unread.to_vec();
        }
    }

    fn icon(badge: bool, busy_dot: Option<bool>) -> Option<Icon> {
        let pixels = icon_rgba_status(ICON_SIZE, badge, busy_dot);
        Icon::from_rgba(pixels, ICON_SIZE, ICON_SIZE)
            .map_err(|e| log::warn!("bad tray icon: {e}"))
            .ok()
    }

    impl Tray for NativeTray {
        fn update(&mut self, model: &TrayModel) {
            self.toggle.set_text(model.toggle_label());
            self.unread.set_text(model.unread_label());
            // The labels follow the language, the ticks the settings (changed in Settings too).
            let settings = self.settings.get();
            self.close.set_text(t("tray.close_to_tray"));
            self.close.set_checked(settings.close_to_tray);
            self.notify.set_text(t("tray.notifications"));
            self.notify.set_checked(settings.notifications);
            self.preview.set_text(t("tray.preview"));
            self.preview.set_checked(settings.show_preview);
            self.sound.set_text(t("tray.sound"));
            self.sound.set_checked(settings.notify_sound);
            self.quit.set_text(t("tray.quit"));
            let muted_all = settings.dnd_until_ms == zalor_ui::mute::FOREVER;
            let timed = !muted_all && settings.dnd_until_ms > crate::notify::Clock::now().now_ms;
            if timed {
                self.dnd.set_text(format!("{} \u{2022}", t("tray.dnd")));
            } else {
                self.dnd.set_text(t("tray.dnd"));
            }
            for (item, key) in self.dnd_choices.iter().zip(DND_KEYS) {
                item.set_text(t(key));
            }
            self.mute_all.set_text(t("tray.mute_all"));
            self.mute_all.set_checked(muted_all);
            if model.signed_in {
                self.list_unread(&model.top_unread);
            } else {
                self.list_unread(&[]);
            }
            if let Err(e) = self.icon.set_tooltip(Some(model.tooltip())) {
                log::debug!("cannot set the tray tooltip: {e}");
            }
            let badge = model.signed_in && model.unread > 0;
            if (badge, model.busy_dot()) != (self.badge, self.busy_dot) {
                self.badge = badge;
                self.busy_dot = model.busy_dot();
                if let Err(e) = self.icon.set_icon(icon(badge, self.busy_dot)) {
                    log::debug!("cannot set the tray icon: {e}");
                }
            }
        }
    }

    pub(super) fn start(actions: TrayActions, presence: &TrayPresence) -> Option<Box<dyn Tray>> {
        match build(actions) {
            Ok(tray) => {
                log::info!("tray icon created");
                Some(Box::new(tray))
            }
            Err(e) => {
                presence.set(false);
                log::warn!("no system tray ({e}); running without a tray icon");
                None
            }
        }
    }

    fn build(actions: TrayActions) -> Result<NativeTray, Box<dyn std::error::Error>> {
        let settings = actions.settings.get();
        let toggle = MenuItem::new(t("tray.hide"), true, None);
        let unread = MenuItem::new(t("tray.not_signed_in"), false, None);
        let close = CheckMenuItem::new(t("tray.close_to_tray"), true, settings.close_to_tray, None);
        let notify =
            CheckMenuItem::new(t("tray.notifications"), true, settings.notifications, None);
        let preview = CheckMenuItem::new(t("tray.preview"), true, settings.show_preview, None);
        let sound = CheckMenuItem::new(t("tray.sound"), true, settings.notify_sound, None);
        let quit = MenuItem::new(t("tray.quit"), true, None);
        let dnd = Submenu::new(t("tray.dnd"), true);
        let dnd_choices = [ids::DND_1H, ids::DND_TOMORROW, ids::DND_OFF]
            .into_iter()
            .zip(DND_KEYS)
            .map(|(id, key)| MenuItem::with_id(id, t(key), true, None))
            .collect::<Vec<_>>();
        for item in &dnd_choices {
            dnd.append(item)?;
        }
        let dnd_choices: [MenuItem; 3] = dnd_choices
            .try_into()
            .map_err(|_| "three do-not-disturb choices")?;
        let mute_all = CheckMenuItem::with_id(ids::MUTE_ALL, t("tray.mute_all"), true, false, None);
        let menu = Menu::new();
        menu.append(&toggle)?;
        menu.append(&unread)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&dnd)?;
        menu.append(&mute_all)?;
        menu.append(&close)?;
        menu.append(&notify)?;
        menu.append(&preview)?;
        menu.append(&sound)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&quit)?;

        let ids: Vec<(MenuId, TrayAction)> = vec![
            (toggle.id().clone(), TrayAction::ToggleVisible),
            (close.id().clone(), TrayAction::ToggleCloseToTray),
            (notify.id().clone(), TrayAction::ToggleNotifications),
            (preview.id().clone(), TrayAction::TogglePreview),
            (sound.id().clone(), TrayAction::ToggleSound),
            (quit.id().clone(), TrayAction::Quit),
        ];
        let menu_actions = actions.clone();
        let shared_settings = actions.settings.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let fixed = ids.iter().find(|(id, _)| *id == event.id);
            if let Some(action) = fixed
                .map(|(_, action)| action.clone())
                .or_else(|| ids::action(event.id.as_ref()))
            {
                menu_actions.run(action);
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                actions.run(TrayAction::ToggleVisible);
            }
        }));

        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_tooltip("zalor")
            .with_menu_on_left_click(false);
        if let Some(icon) = icon(false, None) {
            builder = builder.with_icon(icon);
        }
        Ok(NativeTray {
            icon: builder.build()?,
            menu,
            listed: Vec::new(),
            entries: Vec::new(),
            dnd,
            dnd_choices,
            mute_all,
            busy_dot: None,
            toggle,
            unread,
            close,
            notify,
            preview,
            sound,
            quit,
            settings: shared_settings,
            badge: false,
        })
    }
}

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
        let corner = |dot| pixel(&icon_rgba_status(32, false, dot), 32, 25, 25);
        assert_eq!(corner(Some(true)), RED);
        assert_eq!(corner(Some(false)), GREEN);
        assert_eq!(corner(None), pixel(&icon_rgba(32, false), 32, 25, 25));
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
        let plain = icon_rgba(size, false);
        let badged = icon_rgba(size, true);
        assert_eq!(plain.len(), (size * size * 4) as usize);
        // Corners are transparent, the middle edge is blue, the "Z" bar is white.
        assert_eq!(pixel(&plain, size, 0, 0)[3], 0);
        assert_eq!(pixel(&plain, size, 2, 16), BLUE);
        assert_eq!(pixel(&plain, size, 16, 9), WHITE);
        // The badge sits in the top right.
        assert_eq!(pixel(&badged, size, 25, 6), RED);
        assert_ne!(pixel(&plain, size, 25, 6), RED);
    }
}
