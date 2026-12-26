//! The Linux tray: a `StatusNotifierItem` (ksni) and, on an X11 session with no SNI host, an
//! `XEmbed` icon ([`xembed`]). ksni runs on its own thread; updates go through a channel so the
//! UI thread never waits on D-Bus.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, OfflineReason, ToolTip};

use zalor_ui::{ShellRequest, ShellSender};
use zbus::blocking::{Connection, MessageIterator};

mod menu;
mod text;
mod xembed;

use super::{
    DndChoice, Tray, TrayAction, TrayActions, TrayModel, TrayPresence, icon_rgba_status, t,
};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// How long the tray may be gone (a panel restarting) before a hidden window is shown again.
const GRACE: Duration = Duration::from_secs(3);

/// What to say when neither kind of tray shows the icon.
const NO_TRAY: &str = "no tray icon is shown (no StatusNotifierItem host, and no XEmbed system \
    tray on an X11 session); close-to-tray is off until there is one (on GNOME, install the \
    AppIndicator extension)";

/// Whether anything shows an icon. For SNI it takes a watcher (ksni follows that) and a host
/// registered with it, which ksni does not ask about once told to wait for a watcher. The
/// `XEmbed` icon is allowed only without such a host.
struct Host {
    watcher: AtomicBool,
    registered: AtomicBool,
    /// The `XEmbed` icon is in a tray.
    embedded: AtomicBool,
    presence: TrayPresence,
    window_visible: AtomicBool,
    /// Off during the start, when there is no way back to lose yet.
    started: AtomicBool,
    shell: ShellSender,
    /// The `XEmbed` thread, if there is one. Also keeps `changed` to one caller at a time.
    xembed: Mutex<Option<xembed::Handle>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    fn sni(&self) -> bool {
        self.watcher.load(Ordering::SeqCst) && self.registered.load(Ordering::SeqCst)
    }

    fn changed(self: &Arc<Self>) {
        let xembed = lock(&self.xembed);
        let sni = self.sni();
        if let Some(xembed) = &*xembed {
            xembed.allow(!sni);
        }
        let shown = sni || self.embedded.load(Ordering::SeqCst);
        let was = self.presence.get();
        self.presence.set(shown);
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
        if !self.presence.get() {
            log::warn!("{NO_TRAY}");
            if !self.window_visible.load(Ordering::SeqCst) {
                log::info!("the tray is gone; showing the window");
                self.shell.send(ShellRequest::Show);
            }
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

fn argb(size: u32, badge: u32, busy_dot: Option<bool>) -> ksni::Icon {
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
        let badge = self.model.badge();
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
        log::info!("the StatusNotifierItem watcher is back");
        self.host.watcher.store(true, Ordering::SeqCst);
        self.host.changed();
    }

    fn watcher_offline(&self, reason: OfflineReason) -> bool {
        log::info!("no StatusNotifierItem watcher ({reason:?})");
        self.host.watcher.store(false, Ordering::SeqCst);
        self.host.changed();
        true
    }
}

enum Update {
    Model(TrayModel),
    Shutdown,
}

struct LinuxTray {
    sni: Option<Sender<Update>>,
    host: Arc<Host>,
}

impl Tray for LinuxTray {
    fn update(&mut self, model: &TrayModel) {
        self.host
            .window_visible
            .store(model.visible, Ordering::SeqCst);
        if let Some(sni) = &self.sni {
            let _ = sni.send(Update::Model(model.clone()));
        }
        if let Some(xembed) = &*lock(&self.host.xembed) {
            xembed.update(model.clone());
        }
    }

    fn shutdown(&mut self) {
        if let Some(sni) = &self.sni {
            let _ = sni.send(Update::Shutdown);
        }
        // Taken first: the thread reports through `Host::changed`, which locks this.
        let xembed = lock(&self.host.xembed).take();
        if let Some(mut xembed) = xembed {
            self.host.started.store(false, Ordering::SeqCst);
            xembed.shutdown();
        }
    }
}

/// The X server for the `XEmbed` icon: only in an X11 session. A Wayland session has `DISPLAY`
/// too (`XWayland`), but its bars speak SNI.
fn x11_display(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    if set("WAYLAND_DISPLAY").is_some()
        || set("WAYLAND_SOCKET").is_some()
        || set("XDG_SESSION_TYPE").is_some_and(|t| t == "wayland")
    {
        return None;
    }
    set("DISPLAY")
}

/// Starts the ksni thread. `None` without a session bus.
fn start_sni(actions: TrayActions, host: &Arc<Host>) -> Option<Sender<Update>> {
    if let Err(e) = follow_hosts(host) {
        log::debug!("not following tray hosts: {e}");
    }
    let sni = Sni {
        model: TrayModel::default(),
        actions,
        host: Arc::clone(host),
    };
    // Started at login, zalor can be up before the panel: stay registered for when it comes.
    let handle = match sni.assume_sni_available(true).spawn() {
        Ok(handle) => handle,
        Err(e) => {
            log::info!("no StatusNotifierItem ({e})");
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
    match spawned {
        Ok(_) => Some(tx),
        Err(e) => {
            log::warn!("cannot start the tray update thread: {e}");
            None
        }
    }
}

pub(super) fn start_with(
    actions: TrayActions,
    presence: &TrayPresence,
    x11: Option<&str>,
) -> Option<Box<dyn Tray>> {
    let host = Arc::new(Host {
        // Says otherwise below if there is none (`watcher_offline`, during `spawn`).
        watcher: AtomicBool::new(true),
        registered: AtomicBool::new(true),
        embedded: AtomicBool::new(false),
        presence: presence.clone(),
        window_visible: AtomicBool::new(true),
        started: AtomicBool::new(false),
        shell: actions.shell.clone(),
        xembed: Mutex::new(None),
    });
    let sni = start_sni(actions.clone(), &host);
    if sni.is_none() {
        host.watcher.store(false, Ordering::SeqCst);
    }
    if let Some(display) = x11 {
        let docked = {
            let host = Arc::clone(&host);
            move |embedded| {
                host.embedded.store(embedded, Ordering::SeqCst);
                if embedded {
                    log::info!("tray icon set up (XEmbed system tray)");
                }
                host.changed();
            }
        };
        let xembed = xembed::start(display, actions, !host.sni(), docked);
        *lock(&host.xembed) = xembed;
    }
    // Also tells the XEmbed thread of a host that came while it started.
    host.changed();
    host.started.store(true, Ordering::SeqCst);
    if sni.is_none() && lock(&host.xembed).is_none() {
        log::warn!("no system tray: no session bus and no X11 system tray; running without one");
        return None;
    }
    if host.sni() {
        log::info!("tray icon set up (StatusNotifierItem)");
    } else if !host.presence.get() {
        log::warn!("{NO_TRAY}");
    }
    Some(Box::new(LinuxTray { sni, host }))
}

pub(super) fn start(actions: TrayActions, presence: &TrayPresence) -> Option<Box<dyn Tray>> {
    let display = x11_display(|name| std::env::var(name).ok());
    start_with(actions, presence, display.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xembed_is_for_x11_sessions_only() {
        let with = |vars: &[(&str, &str)]| {
            x11_display(|name| {
                vars.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| (*v).to_owned())
            })
        };
        assert_eq!(with(&[("DISPLAY", ":0")]).as_deref(), Some(":0"));
        assert_eq!(
            with(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "x11")]).as_deref(),
            Some(":0")
        );
        assert_eq!(
            with(&[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "wayland-1")]),
            None
        );
        assert_eq!(
            with(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "wayland")]),
            None
        );
        assert_eq!(with(&[("DISPLAY", "")]), None);
        assert_eq!(with(&[]), None);
    }

    /// A private session bus and X server, never the user's: run with `ZALOR_TEST_X11_DISPLAY`
    /// naming an empty Xvfb, under `dbus-run-session`.
    fn private() -> (String, TrayActions, mpsc::Receiver<ShellRequest>) {
        assert!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|a| a.contains("/tmp/dbus-")),
            "refusing to run on a session bus that is not private"
        );
        let display = std::env::var("ZALOR_TEST_X11_DISPLAY").expect("a private X server");
        let (shell, requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        let settings =
            crate::settings::SharedSettings::new(crate::settings::Settings::default(), None);
        (display, TrayActions { shell, settings }, requests)
    }

    fn wait(what: &str, done: &dyn Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "needs a private X server and session bus"]
    fn an_sni_host_takes_the_icon_from_the_x_tray_and_gives_it_back() {
        struct Watcher;
        #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
        impl Watcher {
            #[expect(clippy::unused_self, reason = "a D-Bus method")]
            fn register_status_notifier_item(&self, service: &str) {
                log::debug!("{service} registered");
            }

            #[zbus(property)]
            #[expect(clippy::unused_self, reason = "a D-Bus property")]
            fn is_status_notifier_host_registered(&self) -> bool {
                true
            }
        }

        let (display, actions, requests) = private();
        let manager = xembed::tests::Manager::new(&display);
        let presence = TrayPresence::default();
        // The manager embeds while the start waits for it, as `--minimized` needs.
        let embedding = thread::spawn(move || {
            manager.embed();
            manager
        });
        let mut tray = start_with(actions, &presence, Some(&display)).expect("a tray");
        let manager = embedding.join().unwrap();
        assert!(presence.get(), "the X tray counts as a tray at once");
        tray.update(&TrayModel::default());

        let watcher = zbus::blocking::connection::Builder::session()
            .and_then(|b| b.serve_at(WATCHER_PATH, Watcher))
            .and_then(|b| b.name(WATCHER))
            .and_then(zbus::blocking::connection::Builder::build)
            .unwrap();
        wait("the X icon goes", &|| manager.icons() == 0);
        assert!(presence.get(), "the SNI host shows it now");

        watcher.release_name(WATCHER).unwrap();
        manager.embed();
        wait("the X icon is back", &|| {
            manager.icons() == 1 && presence.get()
        });
        assert!(
            requests.recv_timeout(GRACE * 2).is_err(),
            "no window popped up"
        );

        // With the window hidden and both trays gone, the window comes back.
        drop(manager);
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(10)),
            Ok(ShellRequest::Show)
        );
        assert!(!presence.get());
        tray.shutdown();
    }

    /// Holds the tray up for a real bar (i3bar, Polybar, stalonetray) driven from outside, and
    /// prints what its clicks ask for, until Quit.
    #[test]
    #[ignore = "driven by hand: needs a private X server with a tray"]
    fn hold_the_icon_for_a_real_tray() {
        let (display, actions, requests) = private();
        let settings = actions.settings.clone();
        let presence = TrayPresence::default();
        let mut tray = start_with(actions, &presence, Some(&display)).expect("a tray");
        println!("presence {}", presence.get());
        let mut model = TrayModel {
            signed_in: true,
            unread: 3,
            visible: false,
            top_unread: vec![zalor_ui::UnreadConv {
                conv: zalor_model::ConvId::new("g1"),
                name: "Nhóm Đà Nẵng".into(),
                count: 3,
            }],
            ..TrayModel::default()
        };
        tray.update(&model);
        let mut was = presence.get();
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        while std::time::Instant::now() < deadline {
            let now = presence.get();
            if now != was {
                println!("presence {now}");
                was = now;
            }
            let dnd = settings.get().dnd_until_ms;
            if let Ok(request) = requests.recv_timeout(Duration::from_millis(100)) {
                println!("request {request:?} (dnd {dnd})");
                if request == ShellRequest::ToggleVisible {
                    model.visible = !model.visible;
                    tray.update(&model);
                }
                if request == ShellRequest::Quit {
                    break;
                }
            }
        }
        println!("dnd {}", settings.get().dnd_until_ms);
        tray.shutdown();
    }
}
