//! tray-icon, living on the main (UI) thread.

use std::sync::Arc;

use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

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
            presence.set(true);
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
    let notify = CheckMenuItem::new(t("tray.notifications"), true, settings.notifications, None);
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
