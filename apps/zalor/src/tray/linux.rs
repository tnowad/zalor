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
        log::warn!(
            "no tray host ({reason:?}); close-to-tray is off until there is one (on GNOME, \
             install the AppIndicator extension)"
        );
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
    // Says so below if there turns out to be no host (`watcher_offline`, during `spawn`).
    presence.set(true);
    // Started at login, zalor can be up before the panel: stay registered for when it comes.
    let handle = match sni.assume_sni_available(true).spawn() {
        Ok(handle) => handle,
        Err(e) => {
            log::warn!("no system tray ({e}); running without a tray icon");
            presence.set(false);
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
        presence.set(false);
        return None;
    }
    log::info!("tray icon set up (StatusNotifierItem)");
    Some(Box::new(KsniTray { tx }))
}
