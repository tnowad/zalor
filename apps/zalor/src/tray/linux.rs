//! ksni on its own thread; updates go through a channel so the UI thread never waits on
//! D-Bus.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, OfflineReason, ToolTip};

use zalor_ui::{ShellRequest, ShellSender};
use zbus::blocking::{Connection, MessageIterator};

use super::{
    DndChoice, Tray, TrayAction, TrayActions, TrayModel, TrayPresence, icon_rgba_status, t,
};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// How long the tray may be gone (a panel restarting) before a hidden window is shown again.
const GRACE: Duration = Duration::from_secs(3);

/// Whether anything shows the icon. It takes a watcher (ksni follows that) and a host
/// registered with it, which ksni does not ask about once told to wait for a watcher.
struct Host {
    watcher: AtomicBool,
    registered: AtomicBool,
    presence: TrayPresence,
    window_visible: AtomicBool,
    /// Off during the start, when there is no way back to lose yet.
    started: AtomicBool,
    shell: ShellSender,
}

impl Host {
    fn changed(self: &Arc<Self>) {
        let shown = self.watcher.load(Ordering::SeqCst) && self.registered.load(Ordering::SeqCst);
        let was = self.presence.0.swap(shown, Ordering::SeqCst);
        if was && !shown && self.started.load(Ordering::SeqCst) {
            let host = Arc::clone(self);
            let waiting = thread::Builder::new()
                .name("zalor-tray-gone".into())
                .spawn(move || {
                    thread::sleep(GRACE);
                    host.show_if_lost();
                });
            if waiting.is_err() {
                self.show_if_lost();
            }
        }
    }

    /// A window closed to a tray that is gone would have no way back.
    fn show_if_lost(&self) {
        if !self.presence.get() && !self.window_visible.load(Ordering::SeqCst) {
            log::info!("the tray is gone; showing the window");
            self.shell.send(ShellRequest::Show);
        }
    }
}

/// Whether the watcher has a host. `false` without a watcher; a watcher that will not say is
/// taken to have one.
fn host_registered(conn: &Connection) -> bool {
    let reply = conn.call_method(
        Some(WATCHER),
        WATCHER_PATH,
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &(WATCHER, "IsStatusNotifierHostRegistered"),
    );
    match reply {
        Ok(reply) => reply
            .body()
            .deserialize::<zbus::zvariant::OwnedValue>()
            .ok()
            .and_then(|v| bool::try_from(v).ok())
            .unwrap_or(true),
        Err(zbus::Error::MethodError(name, ..)) => !matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NameHasNoOwner"
        ),
        Err(_) => true,
    }
}

/// Follows hosts coming and going, on a thread of its own. The signals only say when to ask
/// again, so a forged one changes nothing.
fn follow_hosts(host: &Arc<Host>) -> zbus::Result<()> {
    let signals = Connection::session()?;
    // A second connection: a call made on the one being read can stall behind its own queue.
    let queries = Connection::session()?;
    let dbus = zbus::blocking::fdo::DBusProxy::new(&signals)?;
    dbus.add_match_rule(
        zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(WATCHER)?
            .build(),
    )?;
    dbus.add_match_rule(
        zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, WATCHER)?
            .build(),
    )?;
    let messages = MessageIterator::from(signals);
    // Asked after subscribing, so no change slips by.
    host.registered
        .store(host_registered(&queries), Ordering::SeqCst);
    let host = Arc::clone(host);
    thread::Builder::new()
        .name("zalor-tray-host".into())
        .spawn(move || {
            for message in messages {
                let Ok(message) = message else {
                    return;
                };
                let header = message.header();
                let about_the_watcher = header.message_type() == zbus::message::Type::Signal
                    && match header.interface().map(zbus::names::InterfaceName::as_str) {
                        Some(WATCHER) => true,
                        Some("org.freedesktop.DBus") => message
                            .body()
                            .deserialize::<(String, String, String)>()
                            .is_ok_and(|(name, ..)| name == WATCHER),
                        _ => false,
                    };
                if about_the_watcher {
                    host.registered
                        .store(host_registered(&queries), Ordering::SeqCst);
                    host.changed();
                }
            }
        })?;
    Ok(())
}

struct Sni {
    model: TrayModel,
    actions: TrayActions,
    host: Arc<Host>,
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
        self.host.watcher.store(true, Ordering::SeqCst);
        self.host.changed();
    }

    fn watcher_offline(&self, reason: OfflineReason) -> bool {
        log::warn!(
            "no tray host ({reason:?}); close-to-tray is off until there is one (on GNOME, \
             install the AppIndicator extension)"
        );
        self.host.watcher.store(false, Ordering::SeqCst);
        self.host.changed();
        true
    }
}

enum Update {
    Model(TrayModel),
    Shutdown,
}

struct KsniTray {
    tx: Sender<Update>,
    host: Arc<Host>,
}

impl Tray for KsniTray {
    fn update(&mut self, model: &TrayModel) {
        self.host
            .window_visible
            .store(model.visible, Ordering::SeqCst);
        let _ = self.tx.send(Update::Model(model.clone()));
    }

    fn shutdown(&mut self) {
        let _ = self.tx.send(Update::Shutdown);
    }
}

pub(super) fn start(actions: TrayActions, presence: &TrayPresence) -> Option<Box<dyn Tray>> {
    let host = Arc::new(Host {
        // Says otherwise below if there is none (`watcher_offline`, during `spawn`).
        watcher: AtomicBool::new(true),
        registered: AtomicBool::new(true),
        presence: presence.clone(),
        window_visible: AtomicBool::new(true),
        started: AtomicBool::new(false),
        shell: actions.shell.clone(),
    });
    if let Err(e) = follow_hosts(&host) {
        log::debug!("not following tray hosts: {e}");
    }
    let sni = Sni {
        model: TrayModel::default(),
        actions,
        host: Arc::clone(&host),
    };
    // Started at login, zalor can be up before the panel: stay registered for when it comes.
    let handle = match sni.assume_sni_available(true).spawn() {
        Ok(handle) => handle,
        Err(e) => {
            log::warn!("no system tray ({e}); running without a tray icon");
            presence.set(false);
            return None;
        }
    };
    host.changed();
    host.started.store(true, Ordering::SeqCst);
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
    Some(Box::new(KsniTray { tx, host }))
}
